use anyhow::Result;
use winarter::rules::*;
fn main() -> Result<()> {
    let mut p: Policy = serde_json::from_reader(std::io::stdin())?;
    p.normalize()?;
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("match") => {
            let h = domain(args.get(3).unwrap_or(&String::new()))?;
            println!(
                "{}",
                serde_json::to_string(
                    &p.rules
                        .iter()
                        .filter(|r| r.matches(&args[2], &h))
                        .collect::<Vec<_>>()
                )?
            );
        }
        Some("inspect") => println!(
            "{}",
            serde_json::json!({"conflicts":p.conflicts(),"policy":p})
        ),
        _ => print!("{}", p.export()?),
    }
    Ok(())
}
