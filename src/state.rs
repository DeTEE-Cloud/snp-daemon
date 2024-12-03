#![allow(dead_code)]
use std::fs::remove_file;
use crate::constants::*;
use anyhow::Result;
use std::fs::File;
use std::io::Write;

enum NIC {
    NAT { device: String },
    // TODO: figure how to calculate IF_NAME based on index
    MACVTAP { name: String, device: String },
    IPVTAP { name: String, device: String },
    Bridge { device: String },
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

struct VM {
    uuid: String,
    hostname: String,
    ip: String,
    // requires short format (example: 24)
    subnet: String,
    gateway: String,
    nameserver: String,
    admin_key: String,
    // TODO: add support for multiple NICs
    nic: NIC,
    cpu_type: String,
    vcpus: u32,
    // memory in MB
    memory: u32,
    disk_absolute_path: String,
    // disk size in GB
    disk_size: u32,
    kernel_path: String,
    initrd_path: String,
    ovmf_path: String,
}

impl VM {
    pub fn kernel_params(&self) -> String {
        let ip_string = format!(
            "detee_net={}_{}_{}_{}",
            self.ip, self.subnet, self.gateway, self.nameserver
        );
        let admin_key = format!("detee_admin={}", self.admin_key);
        let hostname = format!("detee_name={}", self.hostname);
        format!("{} {} {}", ip_string, admin_key, hostname)
    }

    pub fn export_vm_env(&self) -> String {
        let mut vars = String::new();

        vars += &format!("IF_DEVICE={}\n", self.nic.device_name());
        if let Some(vtap_name) = self.nic.vtap_name() {
            vars += &format!("IF_NAME={}\n", vtap_name);
        }
        vars += &format!("IF_TYPE={}\n", self.nic.if_type());
        vars += &format!("KERNEL={}\n", self.kernel_path);
        vars += &format!("INITRD={}\n", self.initrd_path);
        vars += &format!("PARAMS={}\n", self.kernel_params());
        vars += &format!("CPU_TYPE={}\n", self.cpu_type);
        vars += &format!("VCPUS={}\n", self.vcpus);
        vars += &format!("MEMORY={}MB\n", self.memory);
        vars += &format!("MAX_MEMORY={}MB\n", self.memory + 256);
        vars += &format!("DISK={}\n", self.disk_absolute_path);
        vars += &format!("DISK_SIZE={}GB\n", self.disk_size);

        todo!();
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
        contents += &format!("ExecStart={}", START_VM_SH);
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
}
