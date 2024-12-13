mod config;
mod state;
mod constants;
mod tcontract;

use crate::config::Config;
use crate::state::NewVMRequest;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let config = Config::from_file(crate::constants::DAEMON_CONFIG_PATH)?;
    let mut res = state::Resources::new(&config.volumes);
    let new_vm_req = NewVMRequest::from_file(&args[1])?;
    let vm = state::VM::new(new_vm_req, &config, &mut res);
    println!("Got VM: {:#?}", vm);
    println!("Starting VM... \n{:?}", vm.unwrap().start());
    Ok(())
}
