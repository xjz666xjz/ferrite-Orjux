mod common;
use common::Radio;
use ferrite_sim::simcore::Stored;

#[test]
fn ft8_opens() {
    let mut r = Radio::with(Stored::Sample);
    let i = ferrite_sim::simcore::jump_names().position(|n| n.contains("FT8")).unwrap();
    println!("name: {}", ferrite_sim::simcore::jump_names().nth(i).unwrap());
    r.sim.jump(i);
    r.run("wait 400ms");
    println!("screen={} text={}", r.screen(), r.text());
    let px = r.sim.screen_rgb();
    std::fs::write("/tmp/ft8.raw", px.iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
}
