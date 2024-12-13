#![allow(dead_code)]
use cidr::{Ipv4Cidr, Ipv6Cidr};
use serde::Deserialize;
use std::collections::HashSet;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::ops::Range;

#[derive(Deserialize, Debug, Clone)]
pub struct Volume {
    pub path: String,
    pub max_reservation_gb: usize,
}

#[derive(Deserialize, Debug)]
pub struct IPv4Range {
    pub subnet: Ipv4Cidr,
    pub gateway: Ipv4Addr,
    pub reserved_addrs: HashSet<Ipv4Addr>,
}

#[derive(Deserialize, Debug)]
pub struct IPv6Range {
    pub subnet: Ipv6Cidr,
    pub gateway: Ipv6Addr,
    pub reserved_addrs: HashSet<Ipv6Addr>,
}

#[derive(Deserialize, Debug)]
pub struct Interface {
    pub driver: InterfaceType,
    pub device: String,
    pub ipv4: Vec<IPv4Range>,
    pub ipv6: Vec<IPv6Range>,
}

#[derive(Deserialize, Debug)]
pub enum InterfaceType {
    MACVTAP,
    IPVTAP,
    Bridge,
}

#[derive(Deserialize, Debug)]
pub struct Config {
    pub max_cores_per_vm: usize,
    pub max_vcpu_reservation: usize,
    pub max_mem_reservation_mb: usize,
    pub network_interfaces: Vec<Interface>,
    pub volumes: Vec<Volume>,
    #[serde(with = "range_format")]
    pub public_port_range: Range<u16>,
    pub max_ports_per_vm: u16,
}

mod range_format {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::ops::Range;

    pub fn serialize<S>(range: &Range<u16>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let range_repr = RangeRepr {
            start: range.start,
            end: range.end,
        };
        range_repr.serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Range<u16>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let range_repr = RangeRepr::deserialize(deserializer)?;
        Ok(range_repr.start..range_repr.end)
    }

    #[derive(Serialize, Deserialize)]
    struct RangeRepr {
        start: u16,
        end: u16,
    }
}

impl Config {
    pub fn load_from_disk(path: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let content = std::fs::read_to_string(path)?;
        let config: Config = serde_yaml::from_str(&content)?;
        Ok(config)
    }
}

