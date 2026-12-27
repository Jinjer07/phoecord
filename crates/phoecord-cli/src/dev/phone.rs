//! `phoecord dev phone` (a trial for iOS): the proxy with the user's plugins for one phone in the same
//! network ([`phoecord_proxy::phone`]). Nothing here runs unless this command is started.

use crate::tf;
use anyhow::{Context, Result, bail};
use phoecord_i18n::Localizer;
use phoecord_installer::launch::Occupant;
use phoecord_plugin_runtime::package::PackageSet;
use phoecord_plugin_runtime::wasm::WasmRuntime;
use phoecord_proxy::config::{Config, Paths};
use phoecord_proxy::{Proxy, phone};
use std::net::IpAddr;
use std::sync::Arc;

#[derive(clap::Args)]
pub struct Args {
    #[arg(long, value_name = "IP")]
    address: Option<IpAddr>,
    #[arg(long, default_value_t = 18464)]
    port: u16,
}

pub fn run(args: Args, paths: &Paths, l10n: &Localizer) -> Result<()> {
    tokio::runtime::Runtime::new()?.block_on(serve(args, paths, l10n))
}

async fn serve(args: Args, paths: &Paths, l10n: &Localizer) -> Result<()> {
    let cfg = Config::load_or_init(&paths.config)?;
    // Two proxies would run the same plugins on the same data.
    if phoecord_installer::launch::probe_proxy(&cfg.listen) != Occupant::Nobody {
        bail!(tf(l10n, "dev-record-err-port", &[("listen", &cfg.listen)]));
    }
    let ip = match args.address {
        Some(ip) => ip,
        None => phone::own_address()?,
    };
    let own_paths = Paths {
        config: paths.config.clone(),
        data: paths.data.clone(),
    };
    let ca_dir = crate::ca_dir(&own_paths)?;
    let listener = phone::bind(ip, args.port).await.with_context(|| {
        let listen = format!("{ip}:{}", args.port);
        tf(l10n, "dev-phone-err-listen", &[("listen", &listen)])
    })?;
    let proxy = Proxy::with_ca_dir(own_paths, cfg, crate::chain(), false, &ca_dir)?;
    phoecord_plugins::register_strings(&proxy.shared.strings);
    match WasmRuntime::shared() {
        Ok(rt) => proxy.watch_packages(
            PackageSet::new(rt, proxy.paths.data.join("plugins"))
                .with_strings(proxy.shared.strings.clone()),
        ),
        Err(e) => tracing::warn!("WASM plugins are off: {e}"),
    }
    proxy.spawn_reloader();
    let door = Arc::new(phone::Door::new()?);
    println!(
        "{}",
        tf(
            l10n,
            "dev-phone-open",
            &[
                ("link", &door.link(listener.local_addr()?)),
                ("fingerprint", &phone::fingerprint(&proxy.ca)),
            ]
        )
    );
    tokio::select! {
        r = phone::serve(proxy, listener, door) => r,
        _ = crate::interrupted() => Ok(()),
    }
}
