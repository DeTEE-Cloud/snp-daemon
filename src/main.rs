mod config;
mod constants;
mod state;
mod tcontract;

use crate::config::Config;
use crate::state::NewVMRequest;
use crate::state::UpdateVMReq;
use std::fs::read_dir;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::load_from_disk(crate::constants::DAEMON_CONFIG_PATH)?;
    let mut res = match state::Resources::load_from_disk() {
        Ok(res) => res,
        Err(e) => {
            println!("Could not load resources from disk: {e:?}");
            println!("Creating new resource calculator.");
            state::Resources::new(&config.volumes)
        }
    };

    for entry in read_dir("/etc/detee/daemon/newvmreq/")? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file() {
            let new_vm_req = NewVMRequest::from_file(path.to_str().unwrap())?;
            let vm = state::VM::new(new_vm_req, &config, &mut res).unwrap();
            vm.start()?;
            println!("started vm {}", vm.uuid);
        }
    }

    for entry in read_dir("/etc/detee/daemon/deletevm/")? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file() {
            let vm_id = path.file_name().unwrap().to_str().unwrap();
            let content = std::fs::read_to_string(
                crate::constants::VM_CONFIG_DIR.to_string() + vm_id + ".yaml",
            )?;
            let vm: crate::state::VM = serde_yaml::from_str(&content)?;
            vm.delete(&mut res)?;
            println!("deleted vm {}", vm.uuid);
        }
    }

    for entry in read_dir("/etc/detee/daemon/updatedvmreq/")? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file() {
            let update_vm_req = UpdateVMReq::from_file(path.to_str().unwrap())?;
            let content = std::fs::read_to_string(
                crate::constants::VM_CONFIG_DIR.to_string() + &update_vm_req.uuid + ".yaml",
            )?;
            let mut vm: crate::state::VM = serde_yaml::from_str(&content)?;
            vm.update(update_vm_req, &config, &mut res).unwrap();
            println!("updated vm {}", vm.uuid);
        }
    }

    Ok(())
}
