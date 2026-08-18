use clap::Parser;
use std::io::IsTerminal;

use prinstall::core::executor::RealExecutor;
use prinstall::{cli, commands, discovery, models, output, privilege};

#[tokio::main]
async fn main() {
    let cli = cli::Cli::parse();

    // Configure ANSI color output before any formatter runs.
    // Respects --json, NO_COLOR, and whether stdout is a terminal.
    output::set_color_enabled(output::detect_color_mode(cli.json));

    match cli.command {
        Some(ref cmd) => run_cli(cmd, &cli).await,
        None => {
            if std::io::stdout().is_terminal() {
                run_tui(&cli).await;
            } else {
                let _ = cli::Cli::parse_from::<[&str; 2], &str>(["prinstall", "--help"]);
            }
        }
    }
}

async fn run_cli(cmd: &cli::Commands, cli: &cli::Cli) {
    // Privilege check for commands that mutate Windows state.
    // `driver list` and `driver show` are read-only — skip the admin gate
    // so techs can audit a machine from a non-elevated shell.
    let driver_mutates = matches!(
        cmd,
        cli::Commands::Driver {
            action: cli::DriverAction::Add { .. } | cli::DriverAction::Remove { .. }
        }
    );
    let needs_admin = matches!(
        cmd,
        cli::Commands::Add { .. }
            | cli::Commands::Remove { .. }
            | cli::Commands::Clean { .. }
            | cli::Commands::Setup { .. }
    ) || driver_mutates;
    if needs_admin && !privilege::is_elevated() {
        eprintln!("Error: Administrator privileges required for this command.");
        eprintln!("Run this command from an elevated terminal or RMM shell.");
        std::process::exit(1);
    }

    match cmd {
        cli::Commands::Scan { subnet, method, timeout, network_only, usb_only } => {
            cmd_scan(subnet.clone(), method.as_deref(), *timeout, *network_only, *usb_only, cli).await
        }
        cli::Commands::Id { ip } => cmd_id(ip, cli).await,
        cli::Commands::Drivers { ip, model } => cmd_drivers(ip, model.as_deref(), cli).await,
        cli::Commands::Add { target, driver, name, model, usb, no_catalog, no_verify, .. } => {
            #[cfg(feature = "sdi")]
            let (no_sdi, sdi_fetch) = match cmd {
                cli::Commands::Add { no_sdi, sdi_fetch, .. } => (*no_sdi, *sdi_fetch),
                _ => unreachable!(),
            };
            #[cfg(not(feature = "sdi"))]
            let (no_sdi, sdi_fetch) = (true, false);
            cmd_add(target, driver.as_deref(), name.as_deref(), model.as_deref(), *usb, no_sdi, *no_catalog, sdi_fetch, *no_verify, cli).await;
        }
        cli::Commands::Remove { target, keep_driver, keep_port } => {
            cmd_remove(target, *keep_driver, *keep_port, cli).await;
        }
        cli::Commands::Clean {
            ip,
            name_match,
            manufacturer,
            keep_driver,
            keep_port,
        } => {
            cmd_clean(
                ip.as_deref(),
                name_match.as_deref(),
                manufacturer.as_deref(),
                *keep_driver,
                *keep_port,
                cli,
            )
            .await;
        }
        cli::Commands::List => cmd_list(cli).await,
        cli::Commands::Driver { action } => cmd_driver(action, cli).await,
        cli::Commands::Setup { action } => cmd_setup(action, cli).await,
        #[cfg(feature = "sdi")]
        cli::Commands::Sdi(action) => cmd_sdi(action, cli).await,
    }
}

async fn cmd_setup(action: &cli::SetupAction, cli: &cli::Cli) {
    let executor = RealExecutor::new(cli.verbose);
    let exit = match action {
        cli::SetupAction::Install { dir } => {
            commands::setup::install(&executor, dir.as_deref(), cli.verbose, cli.json).await
        }
        cli::SetupAction::Uninstall { dir } => {
            commands::setup::uninstall(&executor, dir.as_deref(), cli.verbose, cli.json).await
        }
    };
    std::process::exit(exit);
}

async fn cmd_driver(action: &cli::DriverAction, cli: &cli::Cli) {
    match action {
        cli::DriverAction::Add { target, driver, no_verify } => {
            let exit_code = commands::driver::add(commands::driver::DriverAddArgs {
                target,
                driver: driver.as_deref(),
                no_verify: *no_verify,
                verbose: cli.verbose,
                json: cli.json,
            })
            .await;
            std::process::exit(exit_code);
        }
        cli::DriverAction::Remove { target, force } => {
            let exit_code = commands::driver::remove(commands::driver::DriverRemoveArgs {
                target,
                force: *force,
                verbose: cli.verbose,
                json: cli.json,
            })
            .await;
            std::process::exit(exit_code);
        }
        cli::DriverAction::List => {
            let exit_code = commands::driver::list(commands::driver::DriverListArgs {
                verbose: cli.verbose,
                json: cli.json,
            });
            std::process::exit(exit_code);
        }
        cli::DriverAction::Show { ip, model } => {
            cmd_drivers(ip, model.as_deref(), cli).await;
        }
    }
}

async fn cmd_remove(
    target: &str,
    keep_driver: bool,
    keep_port: bool,
    cli: &cli::Cli,
) {
    let executor = RealExecutor::new(cli.verbose);
    let result = commands::remove::run(
        &executor,
        commands::remove::RemoveArgs {
            target,
            keep_driver,
            keep_port,
            verbose: cli.verbose,
        },
    )
    .await;

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&result).unwrap_or_default());
    } else {
        println!("{}", output::format_remove_result(&result));
    }

    if !result.success {
        std::process::exit(1);
    }
}

async fn cmd_clean(
    ip: Option<&str>,
    name_match: Option<&str>,
    manufacturer: Option<&str>,
    keep_driver: bool,
    keep_port: bool,
    cli: &cli::Cli,
) {
    let executor = RealExecutor::new(cli.verbose);
    let result = commands::clean::run(
        &executor,
        commands::clean::CleanArgs {
            ip,
            name_match,
            manufacturer,
            keep_driver,
            keep_port,
            verbose: cli.verbose,
        },
    )
    .await;

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&result).unwrap_or_default());
    } else {
        print!("{}", commands::clean::format_clean_result(&result));
    }

    if !result.success {
        std::process::exit(1);
    }
}

async fn cmd_add(
    target: &str,
    driver_override: Option<&str>,
    name_override: Option<&str>,
    model_override: Option<&str>,
    usb: bool,
    no_sdi: bool,
    no_catalog: bool,
    sdi_fetch: bool,
    no_verify: bool,
    cli: &cli::Cli,
) {
    let result = commands::add::run(commands::add::AddArgs {
        target,
        driver_override,
        name_override,
        model_override,
        usb,
        force: cli.force,
        no_sdi,
        no_catalog,
        sdi_fetch,
        no_verify,
        community: &cli.community,
        verbose: cli.verbose,
    })
    .await;

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&result).unwrap_or_default());
    } else {
        println!("{}", output::format_install_result(&result));
    }

    if !result.success {
        std::process::exit(1);
    }
}

#[cfg(feature = "sdi")]
async fn cmd_sdi(action: &cli::SdiAction, cli: &cli::Cli) {
    match action {
        cli::SdiAction::Status => commands::sdi::status(cli.verbose),
        cli::SdiAction::Refresh => commands::sdi::refresh(cli.verbose).await,
        cli::SdiAction::List => commands::sdi::list(cli.verbose),
        cli::SdiAction::Prefetch => commands::sdi::prefetch(cli.verbose).await,
        cli::SdiAction::Clean => commands::sdi::clean(cli.verbose),
        cli::SdiAction::Verify => {
            let executor = RealExecutor::new(cli.verbose);
            commands::sdi_verify::run(&executor, cli.json, cli.verbose);
        }
    }
}

async fn cmd_scan(
    subnet: Option<String>,
    method: Option<&str>,
    timeout_ms: Option<u64>,
    network_only: bool,
    usb_only: bool,
    cli: &cli::Cli,
) {
    let scan_method = match method {
        Some("snmp") => discovery::ScanMethod::Snmp,
        Some("port") => discovery::ScanMethod::Port,
        Some("mdns") => discovery::ScanMethod::Mdns,
        _ => discovery::ScanMethod::All,
    };

    // mDNS is multicast — it doesn't need a subnet argument at all.
    // `--method mdns` skips host enumeration entirely.
    let mdns_only = matches!(scan_method, discovery::ScanMethod::Mdns);

    let hosts = if usb_only {
        if cli.verbose {
            eprintln!("[scan] USB-only — skipping network scan");
        }
        Vec::new()
    } else if mdns_only {
        if cli.verbose {
            eprintln!("[scan] mDNS-only scan (no subnet target needed)");
        }
        Vec::new()
    } else {
        let raw_cidr = match subnet {
            Some(s) => s,
            None => {
                if cli.verbose {
                    eprintln!("[scan] No subnet arg — auto-detecting from local NIC...");
                }
                match discovery::subnet::auto_detect_subnet(cli.verbose) {
                    Some(detected) => {
                        // Verbose mode narrates to stderr as usual. In the
                        // non-verbose path we stay silent: RMM wrappers like
                        // SuperOps treat any stderr output as a script error,
                        // and script users always pass an explicit subnet
                        // anyway. The scan proceeds either way.
                        if cli.verbose {
                            eprintln!("[scan] Auto-detected subnet: {detected}");
                        }
                        detected
                    }
                    None => {
                        eprintln!("Could not auto-detect the local subnet.");
                        eprintln!("Please provide a subnet: prinstall scan 192.168.1.0/24");
                        std::process::exit(1);
                    }
                }
            }
        };

        // Normalize so `10.10.20.1/24` becomes `10.10.20.0/24` — the
        // host bits are masked off by the prefix length.
        let cidr = match discovery::subnet::normalize_cidr(&raw_cidr) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("Error: {e}");
                std::process::exit(1);
            }
        };

        if let Err(e) = discovery::subnet::validate_subnet_size(&cidr, cli.force) {
            eprintln!("Error: {e}");
            std::process::exit(1);
        }

        let hosts = match discovery::subnet::parse_cidr(&cidr) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("Error: {e}");
                std::process::exit(1);
            }
        };

        if cli.verbose {
            eprintln!("[scan] Scanning {} hosts on {cidr}...", hosts.len());
        }

        hosts
    };

    let timeout = std::time::Duration::from_millis(timeout_ms.unwrap_or(500));

    let result = if network_only {
        let printers = discovery::scan_subnet(
            hosts,
            &cli.community,
            &scan_method,
            timeout,
            cli.verbose,
        )
        .await;
        models::ScanResult { network: printers, usb: vec![] }
    } else {
        let executor = RealExecutor::new(cli.verbose);
        discovery::full_scan_result(
            hosts,
            &cli.community,
            &scan_method,
            timeout,
            &executor,
            cli.verbose,
        )
        .await
    };

    if cli.json {
        println!("{}", output::format_scan_result_json(&result));
    } else {
        print!("{}", output::format_scan_result_plain(&result));
    }
}

async fn cmd_list(cli: &cli::Cli) {
    let printers = discovery::local::list_local_printers(cli.verbose);
    if cli.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&printers).unwrap_or_else(|_| "[]".to_string())
        );
    } else {
        println!("{}", output::format_list_results(&printers));
    }
}

async fn cmd_id(ip: &str, cli: &cli::Cli) {
    if cli.verbose {
        eprintln!("[id] Querying {ip} via SNMP (community: {})...", cli.community);
    }

    let addr: std::net::Ipv4Addr = match ip.parse() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Error: invalid IP address '{ip}': {e}");
            std::process::exit(1);
        }
    };

    match discovery::snmp::identify_printer(addr, &cli.community, cli.verbose).await {
        Some(printer) => {
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&printer).unwrap());
            } else {
                println!("{}", output::format_printer_id(&printer));
            }
        }
        None => {
            println!("{}", output::format_snmp_failure_guidance(ip));
            std::process::exit(1);
        }
    }
}

async fn cmd_drivers(ip: &str, model_override: Option<&str>, cli: &cli::Cli) {
    if cli.verbose {
        eprintln!("[drivers] Finding drivers for printer at {ip}");
    }

    let executor = RealExecutor::new(cli.verbose);
    let results = commands::drivers::run(
        &executor,
        commands::drivers::DriversArgs {
            ip,
            model_override,
            community: &cli.community,
            verbose: cli.verbose,
        },
    )
    .await;

    if cli.json {
        println!("{}", output::format_driver_results_json(&results));
    } else {
        println!("{}", output::format_driver_results(&results));
    }
}

async fn run_tui(_cli: &cli::Cli) {
    eprintln!("prinstall {} — TUI offline. Use the CLI:", env!("CARGO_PKG_VERSION"));
    eprintln!("  prinstall scan");
    eprintln!("  prinstall id <IP>");
    eprintln!("  prinstall drivers <IP>");
    eprintln!("  prinstall add <IP>");
    eprintln!("  prinstall remove <IP>");
    eprintln!("  prinstall list");
}
