#![allow(dead_code)]
use crate::config::Config;
use crate::constants::*;
use anyhow::anyhow;
use anyhow::Result;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::fs::remove_file;
use std::fs::File;
use std::io::Read;
use std::io::Write;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::process::Command;

#[derive(Debug)]
pub struct Resources {
    // QEMU does not support MHz limiation
    reserved_vcpus: usize,
    reserved_memory: usize,
    reserved_ports: HashSet<u16>,
    storage_pools: Vec<StoragePool>,
    reserved_ips: HashSet<String>,
    reserved_if_names: HashSet<String>,
    // sha256sum -> absolute path
    boot_files: HashSet<String>,
}

impl Resources {
    pub fn new(config_volumes: &Vec<crate::config::Volume>) -> Self {
        let mut storage_pools = Vec::new();
        for config_vol in config_volumes.iter() {
            storage_pools.push(StoragePool {
                path: config_vol.path.clone(),
                // TODO: check if the storage is actualy available at that path
                available_gb: config_vol.max_reservation_gb,
            });
        }
        let mut res = Resources {
            reserved_vcpus: 0,
            reserved_memory: 0,
            reserved_ports: HashSet::new(),
            storage_pools,
            reserved_ips: HashSet::new(),
            reserved_if_names: HashSet::new(),
            boot_files: HashSet::new(),
        };
        res.scan_boot_files().unwrap();
        res
    }

    fn available_storage_pool(&mut self, required_gb: usize) -> Option<String> {
        self.storage_pools.sort_by_key(|p| p.available_gb);
        let pool = self.storage_pools.last()?;
        if pool.available_gb > required_gb {
            return Some(pool.path.clone());
        }
        None
    }

    fn available_ports(&mut self, extra_ports: usize, config: &Config) -> Vec<u16> {
        use rand::Rng;
        let total_ports = extra_ports + 1;
        if config.public_port_range.len() < self.reserved_ports.len() + total_ports as usize {
            return Vec::new();
        }
        if total_ports > config.max_ports_per_vm as usize {
            return Vec::new();
        }
        let mut published_ports = Vec::new();
        for _ in 0..total_ports {
            for _ in 0..5 {
                let port = rand::thread_rng().gen_range(config.public_port_range.clone());
                if self.reserved_ports.get(&port).is_none() {
                    published_ports.push(port);
                }
                break;
            }
        }
        published_ports.sort();
        published_ports
    }

    fn available_if_name(&mut self) -> String {
        use rand::{distributions::Alphanumeric, Rng};
        loop {
            let mut interface_name: String = rand::thread_rng()
                .sample_iter(&Alphanumeric)
                .take(9)
                .map(char::from)
                .collect();
            interface_name = "detee".to_string() + &interface_name;
            if !self.reserved_if_names.contains(&interface_name) {
                return interface_name;
            }
        }
    }

    fn available_ipv4(&mut self, config: &Config) -> Option<VMNIC> {
        for nic in config.network_interfaces.iter() {
            for range in nic.ipv4.iter() {
                for ip in range.subnet.iter().skip(1) {
                    if !range.reserved_addrs.contains(&ip.address())
                        && !self.reserved_ips.contains(&ip.address().to_string())
                        && ip.address() != range.gateway
                    {
                        let if_config = match nic.driver {
                            crate::config::InterfaceType::MACVTAP => InterfaceConfig::MACVTAP {
                                name: self.available_if_name(),
                                device: nic.device.clone(),
                            },
                            crate::config::InterfaceType::IPVTAP => InterfaceConfig::IPVTAP {
                                name: self.available_if_name(),
                                device: nic.device.clone(),
                            },
                            crate::config::InterfaceType::Bridge => InterfaceConfig::Bridge {
                                device: nic.device.clone(),
                            },
                        };
                        let mut ips = Vec::new();
                        ips.push(IPConfig {
                            address: ip.address().to_string(),
                            mask: calc_ipv4_netmask(ip.address(), range.gateway),
                            gateway: range.gateway.to_string(),
                        });
                        return Some(VMNIC { if_config, ips });
                    }
                }
            }
        }
        None
    }

    // TODO: refactor this garbage cause it's only one char different from the previous one
    fn available_ipv6(&mut self, config: &Config) -> Option<VMNIC> {
        for nic in config.network_interfaces.iter() {
            for range in nic.ipv6.iter() {
                for ip in range.subnet.iter().skip(1) {
                    if !range.reserved_addrs.contains(&ip.address())
                        && !self.reserved_ips.contains(&ip.address().to_string())
                        && ip.address() != range.gateway
                    {
                        let if_config = match nic.driver {
                            crate::config::InterfaceType::MACVTAP => InterfaceConfig::MACVTAP {
                                name: self.available_if_name(),
                                device: nic.device.clone(),
                            },
                            crate::config::InterfaceType::IPVTAP => InterfaceConfig::IPVTAP {
                                name: self.available_if_name(),
                                device: nic.device.clone(),
                            },
                            crate::config::InterfaceType::Bridge => InterfaceConfig::Bridge {
                                device: nic.device.clone(),
                            },
                        };
                        let mut ips = Vec::new();
                        ips.push(IPConfig {
                            address: ip.address().to_string(),
                            mask: calc_ipv6_netmask(ip.address(), range.gateway),
                            gateway: range.gateway.to_string(),
                        });
                        return Some(VMNIC { if_config, ips });
                    }
                }
            }
        }
        None
    }

    fn scan_boot_files(&mut self) -> Result<()> {
        for entry in fs::read_dir(VM_BOOT_DIR)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() {
                match compute_sha256(&path) {
                    Ok(hash) => {
                        if *hash == *entry.file_name() {
                            self.boot_files.insert(hash);
                        } else {
                            // TODO: rename file and insert
                        }
                    }
                    Err(e) => return Err(anyhow!("Error computing hash for {:?}: {}", path, e)),
                }
            }
        }
        Ok(())
    }

    fn download_boot_file(&mut self, url: String, sha: String) -> Result<()> {
        if !self.boot_files.contains(&sha) {
            download_and_check_sha(&url, &sha)?;
        }
        self.boot_files.insert(sha);
        Ok(())
    }

    fn reserve_vm_resources(&mut self, vm: &VM) {
        self.reserved_vcpus += vm.vcpus;
        self.reserved_memory += vm.memory_mb;
        for nic in vm.nics.iter() {
            if let Some(vtap) = nic.if_config.vtap_name() {
                self.reserved_if_names.insert(vtap);
            }
            for ip in nic.ips.iter() {
                self.reserved_ips.insert(ip.address.clone());
            }
        }
        for (host_port, _) in vm.fw_ports.iter() {
            self.reserved_ports.insert(*host_port);
        }

        for storage_pool in self.storage_pools.iter_mut() {
            if storage_pool.path == vm.storage_pool_path {
                storage_pool.available_gb -= vm.disk_size_gb;
                break;
            }
        }
    }

    fn free_vm_resources(&mut self, vm: &VM) {
        self.reserved_vcpus -= vm.vcpus;
        self.reserved_memory -= vm.memory_mb;
        for nic in vm.nics.iter() {
            if let Some(vtap) = nic.if_config.vtap_name() {
                self.reserved_if_names.remove(&vtap);
            }
            for ip in nic.ips.iter() {
                self.reserved_ips.remove(&ip.address.clone());
            }
        }
        for (host_port, _) in vm.fw_ports.iter() {
            self.reserved_ports.remove(host_port);
        }
    }
}

#[derive(Debug)]
pub struct StoragePool {
    path: String,
    available_gb: usize,
    // add mechanic to detect storage tier
    // tier: StorageTier,
}

#[derive(Debug)]
pub enum InterfaceConfig {
    // TODO: instead of QEMU userspace NAT, use iptables kernelspace NAT
    // in case of QEMU-base NAT, device name is not needed
    NAT { device: String },
    // TODO: figure how to calculate IF_NAME based on index
    MACVTAP { name: String, device: String },
    IPVTAP { name: String, device: String },
    Bridge { device: String },
}

impl InterfaceConfig {
    fn if_type(&self) -> String {
        match self {
            InterfaceConfig::IPVTAP { .. } => format!("ipvtap"),
            InterfaceConfig::MACVTAP { .. } => format!("macvtap"),
            InterfaceConfig::NAT { .. } => format!("nat"),
            InterfaceConfig::Bridge { .. } => format!("bridge"),
        }
    }

    fn device_name(&self) -> String {
        match self {
            InterfaceConfig::IPVTAP { device, .. } => device.clone(),
            InterfaceConfig::MACVTAP { device, .. } => device.clone(),
            InterfaceConfig::NAT { device, .. } => device.clone(),
            InterfaceConfig::Bridge { device, .. } => device.clone(),
        }
    }

    fn vtap_name(&self) -> Option<String> {
        match self {
            InterfaceConfig::IPVTAP { name, .. } => Some(name.clone()),
            InterfaceConfig::MACVTAP { name, .. } => Some(name.clone()),
            InterfaceConfig::NAT { .. } | InterfaceConfig::Bridge { .. } => None,
        }
    }

    fn is_vtap(&self) -> bool {
        match self {
            InterfaceConfig::IPVTAP { .. } | InterfaceConfig::MACVTAP { .. } => true,
            InterfaceConfig::NAT { .. } | InterfaceConfig::Bridge { .. } => false,
        }
    }
}

#[derive(Debug)]
struct IPConfig {
    address: String,
    // requires short format (example: 24)
    mask: String,
    gateway: String,
}

#[derive(Debug)]
pub struct VMNIC {
    if_config: InterfaceConfig,
    ips: Vec<IPConfig>,
}

impl VMNIC {
    fn new() -> VMNIC {
        todo!("implement this here to improve code elegance of resource reservation");
    }
}

#[derive(Debug)]
pub struct VM {
    uuid: String,
    hostname: String,
    admin_key: String,
    fw_ports: Vec<(u16, u16)>,
    nics: Vec<VMNIC>,
    // currently hardcoded to EPYC-v4
    // cpu_type: String,
    vcpus: usize,
    memory_mb: usize,
    disk_size_gb: usize,
    kernel_sha: String,
    dtrfs_sha: String,
    storage_pool_path: String,
}

#[derive(Deserialize, Debug)]
pub struct NewVMRequest {
    uuid: String,
    hostname: String,
    admin_key: String,
    extra_ports: Vec<u16>,
    public_ipv4: bool,
    public_ipv6: bool,
    disk_size_gb: usize,
    vcpus: usize,
    memory_mb: usize,
    kernel_url: String,
    kernel_sha: String,
    dtrfs_url: String,
    dtrfs_sha: String,
}

impl NewVMRequest {
    pub fn from_file(path: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let content = std::fs::read_to_string(path)?;
        let request: NewVMRequest = serde_yaml::from_str(&content)?;
        Ok(request)
    }
}

#[derive(Debug)]
pub enum VMCreationErrors {
    NATandIPv4Conflict,
    TooManyCores,
    NotEnoughPorts,
    NotEnoughCPU,
    NotEnoughMemory,
    NotEnoughStorage,
    IPv4NotAvailable,
    IPv6NotAvailable,
    BootFileError(String),
}

impl VM {
    pub fn new(
        req: NewVMRequest,
        config: &Config,
        res: &mut Resources,
    ) -> Result<Self, VMCreationErrors> {
        if req.extra_ports.len() > 0 && req.public_ipv4 {
            return Err(VMCreationErrors::NATandIPv4Conflict);
        }
        if config.max_cores_per_vm < req.vcpus {
            return Err(VMCreationErrors::TooManyCores);
        }
        if config.max_vcpu_reservation < res.reserved_vcpus.saturating_add(req.vcpus) {
            return Err(VMCreationErrors::NotEnoughCPU);
        }
        if config.max_mem_reservation_mb < res.reserved_memory.saturating_add(req.memory_mb) {
            return Err(VMCreationErrors::NotEnoughMemory);
        }

        if let Err(kernel_file_error) =
            res.download_boot_file(req.kernel_url, req.kernel_sha.clone())
        {
            return Err(VMCreationErrors::BootFileError(format!(
                "Could not get kernel: {kernel_file_error:?}"
            )));
        };
        if let Err(dtrfs_file_error) = res.download_boot_file(req.dtrfs_url, req.dtrfs_sha.clone())
        {
            return Err(VMCreationErrors::BootFileError(format!(
                "Could not get dtrfs: {dtrfs_file_error:?}"
            )));
        };

        let mut vm_nics = Vec::new();
        if req.public_ipv4 {
            match res.available_ipv4(config) {
                Some(vmnic) => vm_nics.push(vmnic),
                None => return Err(VMCreationErrors::IPv4NotAvailable),
            }
        }
        if req.public_ipv6 {
            match res.available_ipv6(config) {
                Some(mut vmnic) => {
                    if let Some(mut existing_vmnic) = vm_nics.pop() {
                        if vmnic.if_config.device_name() == existing_vmnic.if_config.device_name() {
                            vmnic.ips.append(&mut existing_vmnic.ips);
                            vm_nics.push(vmnic);
                        } else {
                            vm_nics.push(existing_vmnic);
                            vm_nics.push(vmnic);
                        }
                    } else {
                        vm_nics.push(vmnic);
                    }
                }
                None => {
                    return Err(VMCreationErrors::IPv4NotAvailable);
                }
            }
        }

        let mut host_ports: Vec<u16> = Vec::new();
        let mut port_pairs: Vec<(u16, u16)> = Vec::new();
        if !req.public_ipv4 {
            host_ports.append(res.available_ports(req.extra_ports.len(), &config).as_mut());
            if host_ports.len() == 0 {
                return Err(VMCreationErrors::NotEnoughPorts);
            }
            port_pairs.push((host_ports[0], 22));
            for i in 0..req.extra_ports.len() {
                port_pairs.push((host_ports[i + 1], req.extra_ports[i]));
            }
        }

        let storage_pool_path = match res.available_storage_pool(req.disk_size_gb) {
            Some(path) => path,
            None => return Err(VMCreationErrors::NotEnoughStorage),
        };

        let vm = VM {
            uuid: req.uuid,
            hostname: req.hostname,
            admin_key: req.admin_key,
            nics: vm_nics,
            vcpus: req.vcpus,
            memory_mb: req.memory_mb,
            disk_size_gb: req.disk_size_gb,
            kernel_sha: req.kernel_sha,
            dtrfs_sha: req.dtrfs_sha,
            fw_ports: port_pairs,
            storage_pool_path,
        };

        res.reserve_vm_resources(&vm);
        Ok(vm)
    }

    pub fn start(&self) -> Result<()> {
        self.create_disk()?;
        self.write_vm_config()?;
        self.write_systemd_unit_file()?;
        // TODO: systemctl daemon-reload
        // TODO: systemctl start
        // TODO: systemctl enable
        Ok(())
    }

    pub fn delete(&self, res: &mut Resources) -> Result<()> {
        // TODO: systemctl stop
        // TODO: systemctl disable
        res.free_vm_resources(&self);
        self.delete_systemd_unit_file()?;
        // TODO: systemctl daemon-reload
        self.delete_disk()?;
        self.delete_vm_config()?;
        self.delete_vtap_interfaces()?;
        Ok(())
    }

    pub fn deploy(&self) -> Result<()> {
        self.create_disk()?;
        self.write_vm_config()?;
        self.write_systemd_unit_file()?;
        // TODO: daemon-reload, systemctl enable, systemctl start
        Ok(())
    }

    // For the MVP, the T-Contract offers VM+IP+Disk as a bundle.
    // This means we can enforce the path to the disk.
    // This may change in the future as the VM is allowed to have multiple disks.
    pub fn disk_path(&self) -> String {
        let dir = match self.storage_pool_path.ends_with("/") {
            true => self.storage_pool_path.clone(),
            false => self.storage_pool_path.clone() + "/",
        };
        dir + &self.uuid + ".qcow2"
    }

    pub fn kernel_params(&self) -> String {
        let mut ip_string = String::new();
        let mut i = 0;
        for nic in self.nics.iter() {
            for ip in nic.ips.iter() {
                ip_string += &format!(
                    "detee_net_eth{}={}_{}_{} ",
                    i, ip.address, ip.mask, ip.gateway
                );
            }
            i += 1;
        }
        let admin_key = format!("detee_admin={}", self.admin_key);
        let hostname = format!("detee_name={}", self.hostname);
        format!("{} {} {}", ip_string, admin_key, hostname)
    }

    pub fn write_vm_config(&self) -> Result<()> {
        let mut vars = String::new();

        let mut i = 0;
        for nic in self.nics.iter() {
            let mut interface = String::new();
            interface += &format!(r#"export NETWORK_INTERFACE_{}="{}"#, i, nic.if_config.if_type());
            // device is currently ignored in case of NAT cause we assume QEMU userspace NAT
            if let Some(vtap_name) = nic.if_config.vtap_name() {
                interface += &format!("_{}_{}", nic.if_config.device_name(), vtap_name);
            }
            interface += r#"""#;
            vars += &format!(r#"{}"#, interface);
            vars += "\n";
            i += 1;
        }

        let mut ports = String::new();
        for port in self.fw_ports.iter() {
            ports += &format!("{}:{} ", port.0, port.1);
        }
        if ports != "" {
            vars += &format!(r#"NAT_PORT_FW="{}""#, ports.trim_end());
            vars += "\n";
        }

        vars += &format!(
            r#"export KERNEL="{}""#,
            VM_BOOT_DIR.to_string() + &self.kernel_sha
        );
        vars += "\n";
        vars += &format!(
            r#"export INITRD="{}""#,
            VM_BOOT_DIR.to_string() + &self.dtrfs_sha
        );
        vars += "\n";
        vars += &format!(r#"export PARAMS="{}""#, self.kernel_params());
        vars += "\n";
        vars += &format!(r#"export CPU_TYPE="{}""#, QEMU_VM_CPU_TYPE);
        vars += "\n";
        vars += &format!(r#"export VCPUS="{}""#, self.vcpus);
        vars += "\n";
        vars += &format!(r#"export MEMORY="{}M""#, self.memory_mb);
        vars += "\n";
        vars += &format!(r#"export MAX_MEMORY="{}M""#, self.memory_mb + 256);
        vars += "\n";
        vars += &format!(r#"export DISK="{}""#, self.disk_path());
        vars += "\n";

        let mut file = File::create(VM_CONFIG_DIR.to_string() + &self.uuid)?;
        file.write_all(vars.as_bytes())?;
        Ok(())
    }

    pub fn delete_vm_config(&self) -> Result<()> {
        remove_file(VM_CONFIG_DIR.to_string() + &self.uuid)?;
        Ok(())
    }

    pub fn delete_vtap_interfaces(&self) -> Result<()> {
        for nic in self.nics.iter() {
            if let Some(name) = nic.if_config.vtap_name() {
                let result = Command::new("ip")
                    .arg("link")
                    .arg("del")
                    .arg(&name)
                    .output()?;
                if !result.status.success() {
                    return Err(anyhow!(
                        "Could not delete vtap interface {:?}:\n{:?}\n{:?}",
                        name,
                        result.stdout,
                        result.stderr
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn write_systemd_unit_file(&self) -> Result<()> {
        let mut contents = String::new();
        contents += &format!("[Unit]\n");
        contents += &format!("Description=DeTEE {}\n", self.uuid);
        contents += &format!("After=network.target\n");
        contents += &format!("\n");
        contents += &format!("[Service]\n");
        contents += &format!("Type=simple\n");
        contents += &format!("Environment=VM_UUID={}\n", self.uuid);
        contents += &format!("ExecStart={}\n", START_VM_SCRIPT);
        contents += &format!("ExecStop=/bin/kill -s SIGINT $MAINPID\n");
        contents += &format!("Restart=always\n");
        contents += &format!("\n");
        contents += &format!("[Install]\n");
        contents += &format!("WantedBy=multi-user.target\n");

        let mut file = File::create("/etc/systemd/system/".to_string() + &self.uuid + ".service")?;
        file.write_all(contents.as_bytes())?;
        Ok(())
    }

    pub fn delete_systemd_unit_file(&self) -> Result<()> {
        remove_file("/tmp/etc/systemd/system/".to_string() + &self.uuid + ".service")?;
        Ok(())
    }

    pub fn create_disk(&self) -> Result<()> {
        let result = Command::new("qemu-img")
            .arg("create")
            .arg("-f")
            .arg("qcow2")
            .arg(self.disk_path())
            .arg(self.disk_size_gb.to_string() + "G")
            .output()?;
        if !result.status.success() {
            return Err(anyhow!(
                "Could not create VM Disk:\n{:?}\n{:?}",
                String::from_utf8(result.stdout)
                    .unwrap_or("Could not grab stdout from creation script.".to_string()),
                String::from_utf8(result.stderr)
                    .unwrap_or("Could not grab stderr from creation script.".to_string()),
            ));
        }
        Ok(())
    }

    pub fn delete_disk(&self) -> Result<()> {
        remove_file(self.disk_path())?;
        Ok(())
    }
}

fn download_and_check_sha(url: &str, sha: &str) -> Result<()> {
    use reqwest::blocking::get;
    use std::fs::File;
    use std::io::copy;
    use std::path::Path;
    let save_path = VM_BOOT_DIR.to_string() + sha;
    let response = get(url)?;
    if !response.status().is_success() {
        return Err(anyhow!("Failed to download file: {}", response.status()));
    }
    let mut file = File::create(Path::new(&save_path))?;
    copy(&mut response.bytes()?.as_ref(), &mut file)?;
    match compute_sha256(&save_path) {
        Ok(hash) => {
            if hash != sha {
                return Err(anyhow!(
                    "Sha of the downloaded file did not match supplised sha: {} vs {}",
                    hash,
                    sha
                ));
            }
        }
        Err(e) => return Err(anyhow!("Error computing hash for {:?}: {}", save_path, e)),
    }
    Ok(())
}

fn compute_sha256<P: AsRef<Path>>(path: P) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 8192];
    loop {
        let bytes_read = file.read(&mut buffer)?;
        if bytes_read == 0 {
            break;
        }
        hasher.update(&buffer[..bytes_read]);
    }
    let result = hasher.finalize();
    Ok(format!("{:x}", result))
}

fn calc_ipv4_netmask(ip: Ipv4Addr, gateway: Ipv4Addr) -> String {
    // Convert the IPs to u32 for easier bit manipulation
    let ip_u32 = u32::from(ip);
    let gateway_u32 = u32::from(gateway);

    // Find the smallest common prefix
    let mut prefix_len = 0;
    for i in 1..=32 {
        if (ip_u32 >> (32 - i)) == (gateway_u32 >> (32 - i)) {
            prefix_len = i;
        } else {
            break;
        }
    }

    // Return the mask as a string
    prefix_len.to_string()
}

fn calc_ipv6_netmask(ip: Ipv6Addr, gateway: Ipv6Addr) -> String {
    // Convert the IPs to u128 for easier bit manipulation
    let ip_u128 = u128::from(ip);
    let gateway_u128 = u128::from(gateway);

    // Find the smallest common prefix
    let mut prefix_len = 0;
    for i in 1..=128 {
        if (ip_u128 >> (128 - i)) == (gateway_u128 >> (128 - i)) {
            prefix_len = i;
        } else {
            break;
        }
    }

    // Return the mask as a string
    prefix_len.to_string()
}
