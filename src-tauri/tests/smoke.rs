use ligpit_lib::commands::placeholder;

#[test]
fn placeholder_command_is_ok() {
    assert_eq!(placeholder(), "ok");
}
