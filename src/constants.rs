#![allow(dead_code)]

pub(crate) const DEFAULT_OVMF: &str = "/usr/share/edk2/ovmf/OVMF.amdsev.fd";
pub(crate) const BOOT_DIR: &str = "/var/lib/libvirt/detee/";
pub(crate) const VM_CONFIG_DIR: &str = "/etc/detee/daemon/vms/"; 
pub(crate) const CONFIG_PATH: &str = "/etc/detee/daemon/config.json";
pub(crate) const START_VM_SH: &str = "/usr/local/bin/detee/start_qemu_vm.sh";
