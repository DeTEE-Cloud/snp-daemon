#![allow(dead_code)]
pub mod brain {
    tonic::include_proto!("brain");
}

use anyhow::Result;
use brain::{
    brain_daemon_service_client::BrainDaemonServiceClient, DeleteVmReq, ListVmContractsReq,
    NewVmReq, NewVmResp, NodePubkey, NodeResourceReq, RegisterNodeReq, UpdateVmReq, UpdateVmResp,
    VmContract,
};
use lazy_static::lazy_static;
use log::{debug, error, info, warn};
use std::{fs::File, io::Write};
use tokio::{
    sync::mpsc::{Receiver, Sender},
    task::JoinSet,
};
use tokio_stream::{wrappers::ReceiverStream, StreamExt};
use tonic::transport::Channel;

lazy_static! {
    static ref PUBLIC_KEY: String = get_public_key();
}

fn create_secret_key() -> Result<ed25519_dalek::SigningKey> {
    use ed25519_dalek::pkcs8::{spki::der::pem::LineEnding, EncodePrivateKey};
    let key_path = crate::constants::SECRET_KEY_PATH;
    info!("Creating new secret key at {}", key_path);
    let sk = ed25519_dalek::SigningKey::generate(&mut rand_core::OsRng);
    let sk_pem = sk.to_pkcs8_pem(LineEnding::default()).unwrap();
    let mut file = File::create(key_path)?;
    file.write_all(sk_pem.as_bytes())?;
    Ok(sk)
}

fn load_secret_key() -> Result<ed25519_dalek::SigningKey> {
    use ed25519_dalek::pkcs8::DecodePrivateKey;
    let secret_key_pem = match std::fs::read_to_string(crate::constants::SECRET_KEY_PATH) {
        Ok(secret_key_pem) => secret_key_pem,
        Err(e) => {
            warn!("Could not load secret key due to error: {e:?}");
            return Ok(create_secret_key()?);
        }
    };
    Ok(ed25519_dalek::SigningKey::from_pkcs8_pem(&secret_key_pem)?)
}

pub fn get_public_key() -> String {
    use ed25519_dalek::pkcs8::{spki::der::pem::LineEnding, EncodePublicKey};
    let pubkey = load_secret_key()
        .unwrap()
        .verifying_key()
        .to_public_key_pem(LineEnding::default())
        .unwrap()
        .lines()
        .nth(1)
        .unwrap()
        .to_string();
    log::info!("Loaded the following public key: {pubkey}");
    pubkey
}

pub async fn list_contracts(brain_url: String) -> Result<Vec<VmContract>> {
    let mut client = BrainDaemonServiceClient::connect(brain_url).await?;
    let mut contracts = Vec::new();
    let mut grpc_stream = client
        .list_vm_contracts(ListVmContractsReq {
            node_pubkey: PUBLIC_KEY.to_string(),
            ..Default::default()
        })
        .await?
        .into_inner();
    while let Some(stream_update) = grpc_stream.next().await {
        match stream_update {
            Ok(node) => {
                debug!("Received contract from brain: {node:?}");
                contracts.push(node);
            }
            Err(e) => {
                warn!("Received error instead of contracts: {e:?}");
            }
        }
    }
    info!("Brain terminated list_contracts stream.");
    Ok(contracts)
}

async fn listen_for_new_vm_reqs(
    mut client: BrainDaemonServiceClient<Channel>,
    tx: Sender<NewVmReq>,
) -> Result<()> {
    debug!("starting listen_for_new_vm_reqs");
    let node_pubkey = PUBLIC_KEY.clone();
    let mut grpc_stream = client.get_new_vm_reqs(NodePubkey { node_pubkey }).await?.into_inner();
    while let Some(stream_update) = grpc_stream.next().await {
        match stream_update {
            Ok(req) => {
                info!("Received new vm request: {req:?}");
                let _ = tx.send(req).await;
            }
            Err(e) => {
                warn!("Brain disconnected from listen_for_new_vm_reqs: {e}");
            }
        }
    }
    debug!("listen_for_new_vm_reqs is about to exit");
    Ok(())
}

async fn send_newvm_resp(
    mut client: BrainDaemonServiceClient<Channel>,
    rx: Receiver<NewVmResp>,
) -> Result<()> {
    debug!("starting send_newvm_resp stream");
    let rx_stream = ReceiverStream::new(rx);
    client.send_new_vm_resp(rx_stream).await?;
    debug!("send_newvm_resp is about to exit");
    Ok(())
}

async fn send_node_resources(
    mut client: BrainDaemonServiceClient<Channel>,
    rx: Receiver<NodeResourceReq>,
) -> Result<()> {
    debug!("starting send_newvm_resp stream");
    let rx_stream = ReceiverStream::new(rx).map(|mut node_resources| {
        node_resources.node_pubkey = get_public_key();
        node_resources
    });
    client.send_node_resources(rx_stream).await?;
    debug!("send_newvm_resp is about to exit");
    Ok(())
}

async fn register_node(mut client: BrainDaemonServiceClient<Channel>) {
    debug!("Starting node registration...");
    let req = RegisterNodeReq {
        node_pubkey: PUBLIC_KEY.clone(),
        owner_pubkey: "IamTheOwnerOf".to_string() + &PUBLIC_KEY,
    };
    match client.register_node(req).await {
        Ok(_) => {
            info!("Registered as 10.0.10.1 from Bruma/Cyrodiil with ID {}", PUBLIC_KEY.clone())
        }
        Err(e) => error!("Could not register node data: {e:?}"),
    };
}

async fn listen_for_deleted_vms(
    mut client: BrainDaemonServiceClient<Channel>,
    tx: Sender<DeleteVmReq>,
) -> Result<()> {
    debug!("starting listen_for_new_vm_reqs");
    let node_pubkey = PUBLIC_KEY.clone();
    let mut grpc_stream = client.get_delete_vm_req(NodePubkey { node_pubkey }).await?.into_inner();
    while let Some(stream_update) = grpc_stream.next().await {
        match stream_update {
            Ok(req) => {
                info!("Received delete vm request: {req:?}");
                let _ = tx.send(req).await;
            }
            Err(e) => {
                warn!("Brain disconnected from listen_for_deleted_vms: {e}");
            }
        }
    }
    debug!("listen_for_new_vm_reqs is about to exit");
    Ok(())
}

async fn listen_for_update_vm_reqs(
    mut client: BrainDaemonServiceClient<Channel>,
    tx: Sender<UpdateVmReq>,
) -> Result<()> {
    debug!("starting listen_for_update_vm_reqs");
    let node_pubkey = PUBLIC_KEY.clone();
    let mut grpc_stream = client.get_update_vm_req(NodePubkey { node_pubkey }).await?.into_inner();
    while let Some(stream_update) = grpc_stream.next().await {
        match stream_update {
            Ok(req) => {
                info!("Received update vm request: {req:?}");
                let _ = tx.send(req).await;
            }
            Err(e) => {
                warn!("Brain disconnected from listen_for_update_vm_reqs: {e}");
            }
        }
    }
    debug!("listen_for_update_vm_reqs is about to exit");
    Ok(())
}

async fn send_updatevm_resp(
    mut client: BrainDaemonServiceClient<Channel>,
    rx: Receiver<UpdateVmResp>,
) -> Result<()> {
    debug!("starting send_updatevm_resp stream");
    let rx_stream = ReceiverStream::new(rx);
    client.send_update_vm_resp(rx_stream).await?;
    debug!("send_updatevm_resp is about to exit");
    Ok(())
}

pub struct ConnectionData {
    pub brain_url: String,
    pub newvm_tx: Sender<NewVmReq>,
    pub confirm_vm_rx: Receiver<NewVmResp>,
    pub updatevm_tx: Sender<UpdateVmReq>,
    pub confirm_updatevm_rx: Receiver<UpdateVmResp>,
    pub delete_vm_tx: Sender<DeleteVmReq>,
    pub resources_rx: Receiver<NodeResourceReq>,
}

pub async fn connect_and_run(cd: ConnectionData) -> Result<()> {
    let client = BrainDaemonServiceClient::connect(cd.brain_url).await?;
    let mut streaming_tasks = JoinSet::new();

    register_node(client.clone()).await;
    streaming_tasks.spawn(listen_for_new_vm_reqs(client.clone(), cd.newvm_tx));
    streaming_tasks.spawn(send_newvm_resp(client.clone(), cd.confirm_vm_rx));
    streaming_tasks.spawn(listen_for_update_vm_reqs(client.clone(), cd.updatevm_tx));
    streaming_tasks.spawn(send_updatevm_resp(client.clone(), cd.confirm_updatevm_rx));
    streaming_tasks.spawn(listen_for_deleted_vms(client.clone(), cd.delete_vm_tx));
    streaming_tasks.spawn(send_node_resources(client.clone(), cd.resources_rx));

    let task_output = streaming_tasks.join_next().await;
    warn!("One stream exited: {task_output:?}");
    Ok(())
}
