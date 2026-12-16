use circuit_core::{
    atomic_write_locked, build_envelope_follower_u1_fixture, save_circuit, save_layout,
};
use std::path::Path;

fn main() -> anyhow::Result<()> {
    let dir = Path::new("fixtures/envelope-follower-u1");
    std::fs::create_dir_all(dir)?;

    let (circuit, symbols, layout) = build_envelope_follower_u1_fixture();

    save_circuit(&dir.join("envelope_follower_u1.circuit.yaml"), &circuit)?;
    let symbols_yaml = serde_yaml_ng::to_string(&symbols)?;
    atomic_write_locked(
        &dir.join("envelope_follower_u1.symbols.yaml"),
        symbols_yaml.as_bytes(),
    )?;
    save_layout(&dir.join("envelope_follower_u1.layout.yaml"), &layout)?;

    println!(
        "Wrote fixture: {} components, {} blocks, {} nets, {} units, {} review_pins",
        circuit.components.len(),
        circuit.blocks.len(),
        circuit.nets.len(),
        circuit.total_units(),
        circuit.review_pins.len()
    );
    Ok(())
}
