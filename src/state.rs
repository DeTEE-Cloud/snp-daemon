#![allow(dead_code)]
use crate::constants::*;
use anyhow::anyhow;
use anyhow::Result;
use std::collections::HashMap;
use std::collections::HashSet;
use std::fs::remove_file;
use std::fs::File;
use std::io::Write;
use std::ops::Range;
use std::process::Command;

type VMUUID = String;

pub enum NIC {
    // TODO: instead of QEMU userspace NAT, use iptables kernelspace NAT
    // in case of QEMU-base NAT, device name is not needed
    NAT { device: String },
    // TODO: figure how to calculate IF_NAME based on index
    MACVTAP { name: String, device: String },
    IPVTAP { name: String, device: String },
    Bridge { device: String },
}

#[derive(PartialEq)]
enum IPStatus {
    Available,
    Reserved(VMUUID),
    Blacklisted,
}

struct IPData {
    interface: NIC,
    status: IPStatus,
}

pub struct StoragePool {
    path: String,
    max_reservation: u64,
    current_reservation: u64,
    // add mechanic to detect storage tier
    // tier: StorageTier,
}

pub struct PortPool {
    port_range: Range<u16>,
    used_ports: HashSet<u16>,
}

pub struct Resources {
    // QEMU does not support MHz limiation
    mac_vcpus_reservation: u64,
    available_vcpus_reservation: u64,
    total_memory_reservation: u64,
    available_memory_reservation: u64,
    // will be only one StoragePool for now and multiple later
    storage_pools: Vec<StoragePool>,
    ipv4_pool: HashMap<String, IPData>,
    ipv6_pool: HashMap<String, IPData>,
}

impl Resources {
    fn get_available_ipv4(&self) -> usize {
        self.ipv4_pool
            .values()
            .filter(|ip_data| ip_data.status == IPStatus::Available)
            .count()
    }
    fn get_available_ipv6(&self) -> usize {
        self.ipv6_pool
            .values()
            .filter(|ip_data| ip_data.status == IPStatus::Available)
            .count()
    }
}

impl NIC {
    fn if_type(&self) -> String {
        match self {
            NIC::IPVTAP { .. } => format!("ipvtap"),
            NIC::MACVTAP { .. } => format!("macvtap"),
            NIC::NAT { .. } => format!("nat"),
            NIC::Bridge { .. } => format!("bridge"),
        }
    }

    fn device_name(&self) -> String {
        match self {
            NIC::IPVTAP { device, .. } => device.clone(),
            NIC::MACVTAP { device, .. } => device.clone(),
            NIC::NAT { device, .. } => device.clone(),
            NIC::Bridge { device, .. } => device.clone(),
        }
    }

    fn vtap_name(&self) -> Option<String> {
        match self {
            NIC::IPVTAP { name, .. } => Some(name.clone()),
            NIC::MACVTAP { name, .. } => Some(name.clone()),
            NIC::NAT { .. } | NIC::Bridge { .. } => None,
        }
    }

    fn is_vtap(&self) -> bool {
        match self {
            NIC::IPVTAP { .. } | NIC::MACVTAP { .. } => true,
            NIC::NAT { .. } | NIC::Bridge { .. } => false,
        }
    }
}

struct IPConfig {
    address: String,
    // requires short format (example: 24)
    subnet: String,
    gateway: String,
    nameserver: String,
    nic: NIC,
}

pub struct VM {
    uuid: VMUUID,
    hostname: String,
    admin_key: String,
    ips: Vec<IPConfig>,
    // currently hardcoded to EPYC-v4
    // cpu_type: String,
    vcpus: u32,
    // memory in MB
    memory: u32,
    // disk size in GB
    disk_size: u32,
    kernel_path: String,
    initrd_path: String,
    ovmf_path: String,
}

impl VM {
    // For the MVP, the T-Contract offers VM+IP+Disk as a bundle.
    // This means we can enforce the path to the disk.
    // This may change in the future as the VM is allowed to have multiple disks.
    pub fn disk_path(&self) -> String {
        VM_DISK_DIR.to_string() + "/" + &self.uuid + ".qcow2"
    }
    pub fn kernel_params(&self) -> String {
        let mut ip_string = String::new();
        let mut i = 0;
        for ip in self.ips.iter() {
            ip_string += &format!(
                "detee_net_eth{}={}_{}_{}_{}",
                i, ip.address, ip.subnet, ip.gateway, ip.nameserver
            );
            i += 1;
        }
        let admin_key = format!("detee_admin={}", self.admin_key);
        let hostname = format!("detee_name={}", self.hostname);
        format!("{} {} {}", ip_string, admin_key, hostname)
    }

    pub fn export_vm_env(&self) -> String {
        let mut vars = String::new();

        let mut i = 0;
        for ip in self.ips.iter() {
            let mut interface = String::new();
            interface += &format!("NETWORK_INTERFACE_{}={}", i, ip.nic.if_type());
            // device is currently ignored in case of NAT cause we assume QEMU userspace NAT
            if let Some(vtap_name) = ip.nic.vtap_name() {
                interface += &format!("_{}_{}", ip.nic.device_name(), vtap_name);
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

        todo!();
    }

    pub fn delete_vtap_interfaces(&self) -> Result<()> {
        for ip in self.ips.iter() {
            if let Some(name) = ip.nic.vtap_name() {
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

        let mut file = File::create(VM_CONFIG_DIR.to_string() + "/" + &self.uuid)?;
        file.write_all(contents.as_bytes())?;
        Ok(())
    }

    pub fn delete_systemd_unit_file(&self) -> Result<()> {
        remove_file(VM_CONFIG_DIR.to_string() + "/" + &self.uuid)?;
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
