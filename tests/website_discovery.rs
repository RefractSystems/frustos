//! Website discovery and `docs/llms.txt` accuracy tests.

use std::path::Path;

fn read_doc(name: &str) -> Result<String, String> {
    let path = Path::new("docs").join(name);
    std::fs::read_to_string(&path)
        .map_err(|err| format!("failed to read {}: {err}", path.display()))
}

#[test]
fn website_discovery_metadata_links_llms_txt() -> Result<(), String> {
    let index_html = read_doc("index.html")?;
    let sitemap = read_doc("sitemap.xml")?;
    let robots = read_doc("robots.txt")?;
    let cname = read_doc("CNAME")?;

    assert_eq!(cname.trim(), "frustos.com");
    assert!(
        index_html.contains(r#"type="text/plain""#)
            && index_html.contains("https://frustos.com/llms.txt"),
        "docs/index.html must advertise https://frustos.com/llms.txt"
    );
    assert!(
        sitemap.contains("<loc>https://frustos.com/llms.txt</loc>"),
        "docs/sitemap.xml must list https://frustos.com/llms.txt"
    );
    assert!(
        robots.contains("Sitemap: https://frustos.com/sitemap.xml"),
        "docs/robots.txt must reference sitemap.xml"
    );
    Ok(())
}

#[test]
fn website_llms_txt_matches_repo_contents() -> Result<(), String> {
    let llms = read_doc("llms.txt")?;

    let required_snippets = [
        "#![no_std]",
        "1:1 C-ABI",
        "#![forbid(unsafe_code)]",
        "GenHandle",
        "PSPLIM",
        "Kani",
        "Verus",
        "https://virtmcu.com/llms.txt",
        "thumbv6m-none-eabi",
        "thumbv7em-none-eabihf",
        "thumbv8m.main-none-eabihf",
        "riscv32imac-unknown-none-elf",
        "nRF52840",
        "ESP32-C6",
        "GD32W515",
        "nRF9160",
        "STM32F030",
    ];
    for snippet in required_snippets {
        assert!(
            llms.contains(snippet),
            "docs/llms.txt missing required snippet: {snippet}"
        );
    }

    let referenced_repo_paths = [
        "PARITY.md",
        "include/FreeRTOS.h",
        "include/task.h",
        "include/queue.h",
        "include/semphr.h",
        "include/timers.h",
        "include/event_groups.h",
        "include/stream_buffer.h",
        "include/message_buffer.h",
        "src/kernel.rs",
        "src/list.rs",
        "src/queue.rs",
        "src/heap.rs",
        "src/timers.rs",
        "src/stream_buffer.rs",
        "src/verify.rs",
        "src/port/frames.rs",
        "src/port/cortex_m0.rs",
        "src/port/cortex_m4.rs",
        "src/port/cortex_m33.rs",
        "src/port/riscv32.rs",
        "src/port/test_port.rs",
        "verus/kernel_invariants.rs",
        "tests/stack_guard_guest.c",
        "tests/stale_handle_guest.c",
        "tests/stm32g474_aba_guest.c",
        "tests/cycle_bench_guest.c",
        "virtmcu-scenario.usda",
        "virtmcu-scenario-esp32c6.usda",
        "virtmcu-scenario-stack-guard.usda",
        "virtmcu-scenario-c-stack-guard.usda",
        "virtmcu-scenario-3node-relay.usda",
        "virtmcu-scenario-cross-arch.usda",
        "docker/Dockerfile.verify",
        "verify_ports.sh",
    ];
    for rel_path in referenced_repo_paths {
        assert!(
            Path::new(rel_path).exists(),
            "docs/llms.txt references missing repo path: {rel_path}"
        );
    }
    Ok(())
}
