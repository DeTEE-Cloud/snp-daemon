#[allow(dead_code)]
mod config;
mod constants;
mod grpc;
mod state;

use crate::{config::Config, grpc::brain};
use anyhow::Result;
use log::{debug, info, warn};
use tokio::{
    sync::mpsc::{Receiver, Sender},
    time::{sleep, Duration},
};

#[allow(dead_code)]
struct VMHandler {
    new_vm_req_chan: Receiver<brain::NewVmReq>,
    new_vm_resp_chan: Sender<brain::NewVmResp>,
    update_vm_req_chan: Receiver<brain::UpdateVmReq>,
    update_vm_resp_chan: Sender<brain::UpdateVmResp>,
    delete_vm_chan: Receiver<brain::DeleteVmReq>,
    resources_chan: Sender<brain::NodeResourceReq>,
    config: Config,
    res: state::Resources,
}

#[allow(dead_code)]
impl VMHandler {
    fn new(
        new_vm_req_chan: Receiver<brain::NewVmReq>,
        new_vm_resp_chan: Sender<brain::NewVmResp>,
        update_vm_req_chan: Receiver<brain::UpdateVmReq>,
        update_vm_resp_chan: Sender<brain::UpdateVmResp>,
        delete_vm_chan: Receiver<brain::DeleteVmReq>,
        resources_chan: Sender<brain::NodeResourceReq>,
    ) -> Self {
        let config = match Config::load_from_disk(crate::constants::DAEMON_CONFIG_PATH) {
            Ok(config) => config,
            Err(e) => panic!("Could not load config: {e:?}"),
        };
        let res = match state::Resources::load_from_disk() {
            Ok(res) => res,
            Err(e) => {
                warn!("Could not load resources from disk: {e:?}");
                info!("Creating new resource calculator.");
                state::Resources::new(&config.volumes)
            }
        };
        Self {
            new_vm_req_chan,
            new_vm_resp_chan,
            update_vm_req_chan,
            update_vm_resp_chan,
            delete_vm_chan,
            resources_chan,
            config,
            res,
        }
    }

    fn get_available_ips(&self) -> (u32, u32) {
        let mut avail_ipv4 = 0;
        let mut avail_ipv6 = 0;
        for nic in self.config.network_interfaces.iter() {
            for range in nic.ipv4_ranges.iter() {
                avail_ipv4 += (range.last_ip.to_bits() + 1) - range.first_ip.to_bits();
            }
            for range in nic.ipv6_ranges.iter() {
                avail_ipv6 += (range.last_ip.to_bits() + 1) - range.first_ip.to_bits();
            }
        }
        (
            avail_ipv4.saturating_sub(self.res.reserved_ipv4.len() as u32),
            avail_ipv6.saturating_sub(self.res.reserved_ipv6.len() as u128) as u32,
        )
    }

    async fn send_node_resources(&mut self) {
        let (avail_ipv4, avail_ipv6) = self.get_available_ips();
        let mut avail_storage_gb = 0;
        for volume in self.config.volumes.iter() {
            avail_storage_gb += volume.max_reservation_gb;
            if let Some(reservation) = self.res.reserved_storage.get(&volume.path) {
                avail_storage_gb -= reservation;
            }
        }
        let avail_storage_gb = avail_storage_gb as u32;
        let res = brain::NodeResourceReq {
            node_pubkey: String::new(),
            avail_ports: (self.config.public_port_range.len() - self.res.reserved_ports.len())
                as u32,
            avail_ipv4,
            avail_ipv6,
            avail_vcpus: (self.config.max_vcpu_reservation - self.res.reserved_vcpus) as u32,
            avail_memory_mb: (self.config.max_mem_reservation_mb - self.res.reserved_memory) as u32,
            avail_storage_gb,
            max_ports_per_vm: self.config.max_ports_per_vm as u32,
        };
        debug!("sending node resources on brain: {res:?}");
        let _ = self.resources_chan.send(res).await;
    }

    async fn handle_new_vm_req(&mut self, new_vm_req: brain::NewVmReq) {
        debug!("Processing new vm request: {new_vm_req:?}");
        let uuid = new_vm_req.uuid.clone();
        match state::VM::new(new_vm_req.into(), &self.config, &mut self.res) {
            Ok(vm) => match vm.start() {
                Ok(_) => {
                    info!("Succesfully started VM {uuid}");
                    let _ = self.new_vm_resp_chan.send(vm.into()).await;
                    self.send_node_resources().await;
                }
                Err(e) => {
                    log::error!("Could not start VM {uuid}: {e:?}");
                    let _ = self
                        .new_vm_resp_chan
                        .send(brain::NewVmResp {
                            uuid,
                            error: "This node has an internal error. Choose another node."
                                .to_string(),
                            ..Default::default()
                        })
                        .await;
                }
            },
            Err(e) => match e {
                crate::state::VMCreationErrors::VMAlreadyExists(vm) => {
                    log::info!(
                        "Got NewVmReq for VM {}, that already exist. Will send NewVmResp.",
                        vm.uuid
                    );
                    let _ = self.new_vm_resp_chan.send(vm.into()).await;
                }
                _ => {
                    warn!("Refusing to service vm {uuid} due to error: {e:?}");
                    let _ = self
                        .new_vm_resp_chan
                        .send(brain::NewVmResp {
                            uuid,
                            error: format!("{e:?}"),
                            ..Default::default()
                        })
                        .await;
                }
            },
        }
    }

    async fn handle_update_vm_req(&mut self, update_vm_req: brain::UpdateVmReq) -> Result<()> {
        debug!("Processing update vm request: {update_vm_req:?}");
        let vm_id = update_vm_req.uuid.clone();
        let content =
            std::fs::read_to_string(constants::VM_CONFIG_DIR.to_string() + &vm_id + ".yaml")?;
        let mut vm: state::VM = serde_yaml::from_str(&content)?;
        match vm.update(update_vm_req.into(), &self.config, &mut self.res) {
            Ok(_) => {
                info!("Succesfully updated VM {vm_id}");
                let _ = self.update_vm_resp_chan.send(vm.into()).await;
                self.send_node_resources().await;
            }
            Err(e) => {
                debug!("Unable to update vm {vm_id} due to error: {e:?}");
                let _ = self
                    .update_vm_resp_chan
                    .send(brain::UpdateVmResp {
                        uuid: vm_id,
                        error: format!("{e:?}"),
                        ..Default::default()
                    })
                    .await;
            }
        };
        Ok(())
    }

    fn handle_delete_vm(&mut self, delete_vm_req: brain::DeleteVmReq) -> Result<()> {
        let vm_id = delete_vm_req.uuid;
        let content =
            std::fs::read_to_string(constants::VM_CONFIG_DIR.to_string() + &vm_id + ".yaml")?;
        let vm: state::VM = serde_yaml::from_str(&content)?;
        vm.delete(&mut self.res)?;
        Ok(())
    }

    async fn run(mut self) {
        self.send_node_resources().await;
        loop {
            tokio::select! {
                Some(new_vm_req) = self.new_vm_req_chan.recv() => {
                    self.handle_new_vm_req(new_vm_req).await;
                }
                Some(update_vm_req) = self.update_vm_req_chan.recv() => {
                    if let Err(e) = self.handle_update_vm_req(update_vm_req).await {
                        log::error!("Could not update vm: {e:?}");
                    }
                }
                Some(delete_vm_req) = self.delete_vm_chan.recv() => {
                    let uuid = delete_vm_req.uuid.clone();
                    if let Err(e) = self.handle_delete_vm(delete_vm_req) {
                        log::error!("Could not delete vm {uuid}: {e:?}");
                    } else {
                        self.send_node_resources().await;
                    }
                }
                else => {
                    log::error!("All data channels closed.");
                    return;
                }
            }
        }
    }

    fn clear_deleted_contracts(&mut self, contracts: Vec<brain::VmContract>) {
        for uuid in self.res.existing_vms.clone() {
            if contracts.iter().find(|c| c.uuid == uuid).is_none() {
                info!("VM {uuid} exists locally but not found in brain. Deleting...");
                let content = match std::fs::read_to_string(
                    crate::constants::VM_CONFIG_DIR.to_string() + &uuid + ".yaml",
                ) {
                    Ok(content) => content,
                    Err(e) => {
                        log::error!("Could not find VM config for {uuid}. Cannot delete VM: {e:?}");
                        continue;
                    }
                };
                let vm: crate::state::VM = match serde_yaml::from_str(&content) {
                    Ok(vm) => vm,
                    Err(e) => {
                        log::error!("VM config corrupted for {uuid}. Cannot delete VM: {e:?}");
                        continue;
                    }
                };
                match vm.delete(&mut self.res) {
                    Ok(()) => info!("Successfully deleted VM {uuid}"),
                    Err(e) => log::error!("Deletion failed for VM {uuid}: {e:?}"),
                }
            }
        }
    }
}

#[tokio::main]
async fn main() {
    env_logger::builder().filter_level(log::LevelFilter::Debug).init();

    loop {
        let (newvm_tx, newvm_rx) = tokio::sync::mpsc::channel(6);
        let (confirm_vm_tx, confirm_vm_rx) = tokio::sync::mpsc::channel(6);
        let (updatevm_tx, updatevm_rx) = tokio::sync::mpsc::channel(6);
        let (confirm_updatevm_tx, confirm_updatevm_rx) = tokio::sync::mpsc::channel(6);
        let (delete_vm_tx, delete_vm_rx) = tokio::sync::mpsc::channel(6);
        let (resources_tx, resources_rx) = tokio::sync::mpsc::channel(6);

        let mut vm_handler = VMHandler::new(
            newvm_rx,
            confirm_vm_tx,
            updatevm_rx,
            confirm_updatevm_tx,
            delete_vm_rx,
            resources_tx,
        );
        let brain_url = vm_handler.config.brain_url.clone();

        info!("Trying to get VM Contracts from Brain to see if some Contracts got removed...");
        match grpc::list_contracts(brain_url.clone()).await {
            Ok(contracts) => vm_handler.clear_deleted_contracts(contracts),
            Err(e) => log::error!("Could not get contracts from brain: {e:?}"),
        };

        tokio::spawn(async move {
            vm_handler.run().await;
        });

        info!("Connecting to brain...");
        if let Err(e) = grpc::connect_and_run(grpc::ConnectionData {
            brain_url,
            newvm_tx,
            confirm_vm_rx,
            updatevm_tx,
            confirm_updatevm_rx,
            delete_vm_tx,
            resources_rx,
        })
        .await
        {
            log::error!("The connection broke: {e}");
        }
        sleep(Duration::from_secs(3)).await;
    }
}
