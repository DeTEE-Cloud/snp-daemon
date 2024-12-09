#![allow(dead_code)]
use crate::config::Config;
use crate::constants::*;
use anyhow::anyhow;
use anyhow::Result;
use std::collections::HashSet;
use std::fs::remove_file;
use std::fs::File;
use std::io::Write;
use std::process::Command;

pub enum InterfaceConfig {
    // TODO: instead of QEMU userspace NAT, use iptables kernelspace NAT
    // in case of QEMU-base NAT, device name is not needed
    NAT { device: String },
    // TODO: figure how to calculate IF_NAME based on index
    MACVTAP { name: String, device: String },
    IPVTAP { name: String, device: String },
    Bridge { device: String },
}

pub struct StoragePool {
    path: String,
    current_reservation: u64,
    // add mechanic to detect storage tier
    // tier: StorageTier,
}

pub struct Resources {
    // QEMU does not support MHz limiation
    reserved_vcpus: usize,
    reserved_memory: usize,
    used_ports: HashSet<u16>,
    storage_pools: Vec<StoragePool>,
    reserved_ipv4: HashSet<String>,
    reserved_ipv6: HashSet<String>,
    reserved_if_names: HashSet<String>,
}

impl Resources {
    // TODO: improve this to error out if ports are not available
    // be careful with loops
    // server must provide number of ports in the contract or fail
    fn reserve_ports(&mut self, mut nr: u16, config: &Config) -> Vec<u16> {
        use rand::Rng;
        if nr > config.max_ports_per_vm {
            nr = config.max_ports_per_vm;
        }
        let mut published_ports = Vec::new();
        for _ in 0..nr {
            for _ in 0..5 {
                let port = rand::thread_rng().gen_range(config.public_port_range.clone());
                if self.used_ports.insert(port) {
                    published_ports.push(port);
                }
                break;
            }
        }
        Vec::new()
    }

    fn reserve_vm_if(&mut self) -> String {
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

    fn reserve_public_ipv4(&mut self, config: &Config) -> Option<VMNIC> {
        for nic in config.network_interfaces.iter() {
            for range in nic.ipv4.iter() {
                for ip in range.subnet.iter() {
                    if !range.reserved_addrs.contains(&ip.address())
                        && !self.reserved_ipv4.contains(&ip.to_string())
                    {
                        let if_config = match nic.driver {
                            crate::config::InterfaceType::MACVTAP => InterfaceConfig::MACVTAP {
                                name: self.reserve_vm_if(),
                                device: nic.device.clone(),
                            },
                            crate::config::InterfaceType::IPVTAP => InterfaceConfig::IPVTAP {
                                name: self.reserve_vm_if(),
                                device: nic.device.clone(),
                            },
                            crate::config::InterfaceType::Bridge => InterfaceConfig::Bridge {
                                device: nic.device.clone(),
                            },
                        };
                        let mut ips = Vec::new();
                        let mask = ip
                            .network()
                            .to_string()
                            .split('/')
                            .next()
                            .unwrap()
                            .to_string();
                        ips.push(IPConfig {
                            address: ip.address().to_string(),
                            subnet: mask,
                            gateway: range.gateway.to_string(),
                        });
                        return Some(VMNIC { if_config, ips });
                    }
                }
            }
        }
        None
    }

    fn reserve_public_ipv6(&mut self, config: &Config) -> Option<VMNIC> {
        for nic in config.network_interfaces.iter() {
            for range in nic.ipv6.iter() {
                for ip in range.subnet.iter() {
                    if !range.reserved_addrs.contains(&ip.address())
                        && !self.reserved_ipv6.contains(&ip.to_string())
                    {
                        let if_config = match nic.driver {
                            crate::config::InterfaceType::MACVTAP => InterfaceConfig::MACVTAP {
                                name: self.reserve_vm_if(),
                                device: nic.device.clone(),
                            },
                            crate::config::InterfaceType::IPVTAP => InterfaceConfig::IPVTAP {
                                name: self.reserve_vm_if(),
                                device: nic.device.clone(),
                            },
                            crate::config::InterfaceType::Bridge => InterfaceConfig::Bridge {
                                device: nic.device.clone(),
                            },
                        };
                        let mut ips = Vec::new();
                        let mask = ip
                            .network()
                            .to_string()
                            .split('/')
                            .next()
                            .unwrap()
                            .to_string();
                        ips.push(IPConfig {
                            address: ip.address().to_string(),
                            subnet: mask,
                            gateway: range.gateway.to_string(),
                        });
                        return Some(VMNIC { if_config, ips });
                    }
                }
            }
        }
        None
    }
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

struct IPConfig {
    address: String,
    // requires short format (example: 24)
    subnet: String,
    gateway: String,
}

pub struct VMNIC {
    if_config: InterfaceConfig,
    ips: Vec<IPConfig>,
}

impl VMNIC {
    fn new() -> VMNIC {
        todo!("implement this here to improve code elegance of resource reservation");
    }
}

pub struct VM {
    uuid: String,
    hostname: String,
    admin_key: String,
    fw_ports: Vec<u16>,
    nics: Vec<VMNIC>,
    // currently hardcoded to EPYC-v4
    // cpu_type: String,
    vcpus: usize,
    // memory in MB
    memory: usize,
    // disk size in GB
    disk_size: usize,
    kernel_path: String,
    kernel_sha: String,
    initrd_path: String,
    initrd_sha: String,
}

pub struct NewVMRequest {
    uuid: String,
    hostname: String,
    admin_key: String,
    forwarded_ports: Vec<u16>,
    public_ipv4: bool,
    public_ipv6: bool,
    disk_size: usize,
    vcpus: usize,
    memory: usize,
    kernel_path: String,
    kernel_sha: String,
    initrd_path: String,
    initrd_sha: String,
}

pub enum VMCreationErrors {
    NATandIPv4Conflict,
    TooManyCores,
    NotEnoughCPU,
    NotEnoughMemory,
    NotEnoughStorage,
    IPv4NotAvailable,
    IPv6NotAvailable,
}

impl VM {
    pub fn new(
        req: NewVMRequest,
        config: &Config,
        res: &mut Resources,
    ) -> Result<Self, VMCreationErrors> {
        if req.forwarded_ports.len() > 0 && req.public_ipv4 {
            return Err(VMCreationErrors::NATandIPv4Conflict);
        }
        if config.max_cores_per_vm < req.vcpus {
            return Err(VMCreationErrors::TooManyCores);
        }
        if config.max_vcpu_reservation < res.reserved_vcpus.saturating_add(req.vcpus) {
            return Err(VMCreationErrors::NotEnoughCPU);
        }
        if config.max_mem_reservation < res.reserved_memory.saturating_add(req.memory) {
            return Err(VMCreationErrors::NotEnoughMemory);
        }
        let mut vm_nics = Vec::new();
        if req.public_ipv4 {
            match res.reserve_public_ipv4(config) {
                Some(vmnic) => vm_nics.push(vmnic),
                None => return Err(VMCreationErrors::IPv4NotAvailable),
            }
        }
        if req.public_ipv6 {
            match res.reserve_public_ipv4(config) {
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
                None => return Err(VMCreationErrors::IPv4NotAvailable),
            }
        }

        Ok(VM {
            uuid: req.uuid,
            hostname: req.hostname,
            admin_key: req.admin_key,
            nics: vm_nics,
            vcpus: req.vcpus,
            memory: req.memory,
            disk_size: req.disk_size,
            kernel_sha: req.kernel_sha,
            initrd_sha: req.initrd_sha,
            fw_ports: todo!(),
            kernel_path: todo!(),
            initrd_path: todo!(),
        })
    }

    pub fn deploy(&self) -> Result<()> {
        self.create_disk()?;
        self.write_vm_config()?;
        self.write_systemd_unit_file()?;
        // TODO: daemon-reload, systemctl enable, systemctl start
        Ok(())
    }

    pub fn delete(&self) -> Result<()> {
        // TODO: systemctl disable, systemctl stop
        self.delete_disk()?;
        self.delete_vtap_interfaces()?;
        self.delete_systemd_unit_file()?;
        // TODO: systemctl daemon-reload
        Ok(())
    }

    // For the MVP, the T-Contract offers VM+IP+Disk as a bundle.
    // This means we can enforce the path to the disk.
    // This may change in the future as the VM is allowed to have multiple disks.
    pub fn disk_path(&self) -> String {
        VM_DISK_DIR.to_string() + "/" + &self.uuid + ".qcow2"
    }

    pub fn kernel_params(&self) -> String {
        let mut ip_string = String::new();
        let mut i = 0;
        for nic in self.nics.iter() {
            for ip in nic.ips.iter() {
                ip_string += &format!(
                    "detee_net_eth{}={}_{}_{}",
                    i, ip.address, ip.subnet, ip.gateway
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
            interface += &format!("NETWORK_INTERFACE_{}={}", i, nic.if_config.if_type());
            // device is currently ignored in case of NAT cause we assume QEMU userspace NAT
            if let Some(vtap_name) = nic.if_config.vtap_name() {
                interface += &format!("_{}_{}", nic.if_config.device_name(), vtap_name);
            }
            vars += &format!("{}\n", interface);
            i += 1;
        }

        vars += &format!("KERNEL={}\n", self.kernel_path);
        vars += &format!("INITRD={}\n", self.initrd_path);
        vars += &format!("PARAMS={}\n", self.kernel_params());
        vars += &format!("CPU_TYPE={}\n", QEMU_VM_CPU_TYPE);
        vars += &format!("VCPUS={}\n", self.vcpus);
        vars += &format!("MEMORY={}MB\n", self.memory);
        vars += &format!("MAX_MEMORY={}MB\n", self.memory + 256);
        vars += &format!("DISK={}\n", self.disk_path());
        vars += &format!("DISK_SIZE={}GB\n", self.disk_size);

        let mut file = File::create(VM_CONFIG_DIR.to_string() + "/" + &self.uuid)?;
        file.write_all(vars.as_bytes())?;
        Ok(())
    }

    pub fn delete_vm_config(&self) -> Result<()> {
        remove_file(VM_CONFIG_DIR.to_string() + "/" + &self.uuid)?;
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
        contents += &format!("[Unit]");
        contents += &format!("Description=DeTEE {}", self.uuid);
        contents += &format!("After=network.target");
        contents += &format!("");
        contents += &format!("[Service]");
        contents += &format!("Type=simple");
        contents += &format!("Environment=VM_UUID={}", self.uuid);
        contents += &format!("ExecStart={}", START_VM_SCRIPT);
        contents += &format!("ExecStop=/bin/kill -s SIGINT $MAINPID");
        contents += &format!("Restart=always");
        contents += &format!("");
        contents += &format!("[Install]");
        contents += &format!("WantedBy=multi-user.target");

        let mut file = File::create("/etc/systemd/system/".to_string() + &self.uuid + ".service")?;
        file.write_all(contents.as_bytes())?;
        Ok(())
    }

    pub fn delete_systemd_unit_file(&self) -> Result<()> {
        remove_file("/etc/systemd/system/".to_string() + &self.uuid + ".service")?;
        Ok(())
    }

    pub fn create_disk(&self) -> Result<()> {
        let result = Command::new("qemu-img")
            .arg("create")
            .arg("-f")
            .arg(self.disk_path())
            .arg(self.disk_size.to_string() + "G")
            .output()?;
        if !result.status.success() {
            return Err(anyhow!(
                "Could not create VM Disk:\n{:?}\n{:?}",
                result.stdout,
                result.stderr
            ));
        }
        Ok(())
    }

    pub fn delete_disk(&self) -> Result<()> {
        remove_file(self.disk_path())?;
        Ok(())
    }
}
