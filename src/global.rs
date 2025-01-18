use anyhow::Result;
use lazy_static::lazy_static;
use log::{info, warn};
use std::{fs::File, io::Write};

pub(crate) const VM_BOOT_DIR: &str = "/var/lib/detee/boot/";
pub(crate) const USED_RESOURCES: &str = "/etc/detee/daemon/used_resources.yaml";
pub(crate) const VM_CONFIG_DIR: &str = "/etc/detee/daemon/vms/";
pub(crate) const SECRET_KEY_PATH: &str = "/etc/detee/daemon/node_secret_key.pem";
pub(crate) const DAEMON_CONFIG_PATH: &str = "/etc/detee/daemon/config.yaml";
pub(crate) const START_VM_SCRIPT: &str = "/usr/local/bin/detee/start_qemu_vm.sh";
// TODO: research if other CPU types provide better performance
pub(crate) const QEMU_VM_CPU_TYPE: &str = "EPYC-v4";
// If you modify this, also modify scripts/start_qemu_vm.sh
pub(crate) const OVMF_HASH: &str =
    "0346619257269b9a61ee003e197d521b8e2283483070d163a34940d6a1d40d76";
pub(crate) const OVMF_URL: &str =
    "https://drive.google.com/uc?export=download&id=1V-vLkaiLaGmFSjrN84Z6nELQOxKNAoSJ";

lazy_static! {
    pub static ref PUBLIC_KEY: String = get_public_key();
    pub static ref IP_INFO: IPInfo = get_ip_info().unwrap();
}

fn create_secret_key() -> Result<ed25519_dalek::SigningKey> {
    use ed25519_dalek::pkcs8::{spki::der::pem::LineEnding, EncodePrivateKey};
    let key_path = SECRET_KEY_PATH;
    info!("Creating new secret key at {}", key_path);
    let sk = ed25519_dalek::SigningKey::generate(&mut rand_core::OsRng);
    let sk_pem = sk.to_pkcs8_pem(LineEnding::default()).unwrap();
    let mut file = File::create(key_path)?;
    file.write_all(sk_pem.as_bytes())?;
    Ok(sk)
}

fn load_secret_key() -> Result<ed25519_dalek::SigningKey> {
    use ed25519_dalek::pkcs8::DecodePrivateKey;
    let secret_key_pem = match std::fs::read_to_string(SECRET_KEY_PATH) {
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

#[derive(serde::Deserialize, Clone)]
pub struct IPInfo {
    pub country: String,
    pub region: String,
    pub city: String,
    pub ip: String,
}

fn get_ip_info() -> anyhow::Result<IPInfo> {
    let body = reqwest::blocking::get("https://ipinfo.io/".to_string())?.text()?;
    info!("Got the following data from ipinfo.io: {body}");
    Ok(serde_json::de::from_str(&body)?)
}
