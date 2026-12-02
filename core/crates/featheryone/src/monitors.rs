use serde_json::Value;

use crate::manifest::Monitors;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Main,
    Top,
}

pub fn role_of(monitor: &Value, config: &Monitors) -> Option<Role> {
    let model = monitor["model"].as_str();
    let description = monitor["description"].as_str();
    let is =
        |wanted: &str| model == Some(wanted) || description.is_some_and(|d| d.contains(wanted));
    if is(&config.main) {
        Some(Role::Main)
    } else if is(&config.top) {
        Some(Role::Top)
    } else {
        None
    }
}

pub fn find<'a>(monitors: &'a [Value], role: Role, config: &Monitors) -> Option<&'a Value> {
    monitors.iter().find(|m| role_of(m, config) == Some(role))
}

#[cfg(test)]
mod tests {
    use super::{find, role_of, Role};
    use crate::manifest::Monitors;
    use serde_json::json;

    const MAIN_DESC: &str = "Samsung Electric Company LC24RG50 0x01010101";
    const TOP_DESC: &str = "Samsung Electric Company SAMSUNG";

    fn monitor(id: i64, name: &str, model: &str, description: &str) -> serde_json::Value {
        json!({
            "id": id,
            "name": name,
            "description": description,
            "model": model,
            "activeWorkspace": {"id": id + 1, "name": (id + 1).to_string()},
            "focused": id == 0,
        })
    }

    #[test]
    fn roles_come_from_the_model_not_from_the_connector() {
        let config = Monitors::default();
        let main = monitor(0, "DP-2", "LC24RG50", MAIN_DESC);
        let top = monitor(1, "HDMI-A-1", "SAMSUNG", TOP_DESC);
        assert_eq!(role_of(&main, &config), Some(Role::Main));
        assert_eq!(role_of(&top, &config), Some(Role::Top));
        let monitors = [main, top];
        assert_eq!(
            find(&monitors, Role::Main, &config).unwrap()["name"],
            "DP-2"
        );
        assert_eq!(
            find(&monitors, Role::Top, &config).unwrap()["name"],
            "HDMI-A-1"
        );
    }

    #[test]
    fn roles_do_not_change_when_the_connectors_change() {
        let config = Monitors::default();
        let monitors = [
            monitor(1, "HDMI-A-2", "SAMSUNG", TOP_DESC),
            monitor(0, "DP-4", "LC24RG50", MAIN_DESC),
        ];
        assert_eq!(role_of(&monitors[0], &config), Some(Role::Top));
        assert_eq!(role_of(&monitors[1], &config), Some(Role::Main));
        assert_eq!(
            find(&monitors, Role::Main, &config).unwrap()["name"],
            "DP-4"
        );
        assert_eq!(
            find(&monitors, Role::Top, &config).unwrap()["name"],
            "HDMI-A-2"
        );
    }

    #[test]
    fn description_serves_when_the_model_does_not_decide() {
        let config = Monitors::default();
        let main = json!({"name": "DP-2", "description": MAIN_DESC});
        let top = json!({"name": "HDMI-A-1", "model": "", "description": TOP_DESC});
        assert_eq!(role_of(&main, &config), Some(Role::Main));
        assert_eq!(role_of(&top, &config), Some(Role::Top));
    }

    #[test]
    fn main_description_does_not_count_as_the_top_model() {
        let config = Monitors::default();
        let main = monitor(0, "DP-2", "LC24RG50", MAIN_DESC);
        assert_eq!(role_of(&main, &config), Some(Role::Main));
    }

    #[test]
    fn unknown_monitor_has_no_role() {
        let config = Monitors::default();
        let other = monitor(0, "DP-1", "AOC", "AOC International ABC");
        assert_eq!(role_of(&other, &config), None);
        assert_eq!(find(&[other], Role::Main, &config), None);
        assert_eq!(find(&[], Role::Main, &config), None);
    }

    #[test]
    fn find_uses_the_configured_models() {
        let config = Monitors {
            main: "AOC".into(),
            top: "PHILIPS".into(),
        };
        let a = monitor(0, "DP-3", "AOC", "AOC");
        let b = monitor(1, "DP-1", "PHILIPS", "PHILIPS");
        assert_eq!(role_of(&a, &config), Some(Role::Main));
        assert_eq!(role_of(&b, &config), Some(Role::Top));
        let monitors = [b, a];
        assert_eq!(
            find(&monitors, Role::Main, &config).unwrap()["model"],
            "AOC"
        );
    }

    #[test]
    fn find_returns_the_first_monitor_of_the_role() {
        let config = Monitors::default();
        let monitors = [
            monitor(0, "DP-2", "LC24RG50", MAIN_DESC),
            monitor(1, "DP-4", "LC24RG50", MAIN_DESC),
        ];
        assert_eq!(
            find(&monitors, Role::Main, &config).unwrap()["name"],
            "DP-2"
        );
    }
}
