//! Local rule inspection and integration-test helper. Excluded from app bundles.
use anyhow::Result;
use winarter::rules::*;
fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("games") {
        let report = winarter::games::Scanner::default().scan();
        let mut conns = winarter::verge::controller()
            .and_then(|api| api.get("/connections"))
            .map(|raw| winarter::discovery::connections(&raw))
            .unwrap_or_default();
        let mut detected = report.devices(&mut conns);
        for booster in &mut detected {
            booster.app = basename(&booster.app).to_owned();
            booster.launcher.clear();
            for game in &mut booster.games {
                game.app = basename(&game.app).to_owned()
            }
        }
        println!(
            "{}",
            serde_json::json!({"accelerators":detected,"gameCount":report.games.len(),"games":report.games.iter().map(|g|serde_json::json!({"name":g.name,"source":g.source,"exe":basename(&g.app)})).collect::<Vec<_>>(),"running":report.games.iter().filter(|g|g.running).map(|g|basename(&g.app)).collect::<Vec<_>>(),"attributed":conns.iter().filter(|c|c["gameApp"].is_string()).count()})
        );
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("doctor") {
        let apps = winarter::discovery::discover();
        let cfg = winarter::verge::runtime()?;
        let controller = winarter::http::Controller::from(&cfg)?;
        let profile = winarter::verge::current()?;
        println!(
            "{}",
            serde_json::json!({"installed":apps.iter().filter(|a|a.installed).count(),"running":apps.iter().filter(|a|a.running).count(),"activeTcp":apps.iter().filter(|a|a.online).count(),"rules":cfg["rules"].as_array().map(Vec::len),"profileScript":profile.path.is_file(),"controllerOnline":controller.get("/version").is_ok()})
        );
        return Ok(());
    }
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
                        .filter(
                            |r| r.matches(args.get(2).map(String::as_str).unwrap_or_default(), &h)
                        )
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
