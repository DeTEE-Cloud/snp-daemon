#![allow(dead_code)]
// this is defined in the engine but we will mock it here for now

pub struct FinalizedTContract {
    pub owner: String,
    pub user: String,
    pub alloc: ResourceAllocation,
    pub kernel_uri: String,
    pub kernel_sha: String,
    pub initrd_uri: String,
    pub initrd_sha: String,
}

#[derive(Default)]
pub struct ResourceAllocation {
    pub vcpus: usize,
    pub memory: usize,
    pub storage: usize,
    pub published_ports: Vec<u16>,
    // storage tier: not part of MVP
    // pub storage_tier: usize,
    pub public_ipv4: Option<String>,
    pub public_ipv6: Option<String>,
}
