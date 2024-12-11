mod config;
mod state;
mod constants;
mod tcontract;

use crate::config::Config;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::from_file("test_data/config1.yaml")?;
    println!("{:#?}", config);
    let config = Config::from_file("test_data/config2.yaml")?;
    println!("{:#?}", config);
    let config = Config::from_file("test_data/config3.yaml")?;
    println!("{:#?}", config);
    let config = Config::from_file("test_data/config4.yaml")?;
    println!("{:#?}", config);
    let config = Config::from_file("test_data/config5.yaml")?;
    println!("{:#?}", config);
    Ok(())
}
