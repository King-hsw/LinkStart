use link_start_core::SearchEngine;
use link_start_sys::AppScanner;

fn main() {
    let apps = AppScanner::scan_sync();
    println!("扫描完成，共发现 {} 个本机应用：", apps.len());

    let mut engine = SearchEngine::default();
    engine.update_provider_items("builtin.apps", apps);

    for item in engine.search("", Some(15)) {
        println!(
            "- {} | keywords={:?} | subtitle={}",
            item.title,
            item.keywords,
            item.subtitle.as_deref().unwrap_or("-")
        );
    }
}
