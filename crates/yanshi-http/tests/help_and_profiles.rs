
use yanshi_server::Profile;

#[test]
fn the_help_lists_every_profile() {
    let help = yanshi_http::server::HttpOptions::help();
    let mut missing = Vec::new();
    for profile in Profile::ALL {
        let name = profile.as_str();
        if !help.contains(name) {
            missing.push(name);
        }
    }
    assert!(
        missing.is_empty(),
        "这些 profile 没在 --help 里列出来：{missing:?}\n--- help ---\n{help}"
    );
    assert!(help.contains("缺省"), "应当说明缺省启用哪些：{help}");
    assert!(
        help.contains("semantic"),
        "应当点名按裁定只预留不开发的那一组：{help}"
    );
}
