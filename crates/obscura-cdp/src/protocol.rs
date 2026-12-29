//! The subset of the Chrome DevTools Protocol this server implements.
//!
//! A raw CDP client discovers what it can call through `/json/protocol`, so
//! the endpoint must describe the implemented domains, commands and events,
//! not just the protocol version. `protocol.json` is the official
//! devtools-protocol definition
//! (<https://github.com/ChromeDevTools/devtools-protocol>, `json/browser_protocol.json`
//! and `json/js_protocol.json`) filtered to the method and event names handled
//! in this crate, with type definitions pruned to those reachable from the
//! kept members. Descriptions are stripped to keep the checked-in document
//! small. Regenerate it when a CDP method is added or removed.

/// The protocol document served at `/json/protocol`.
pub const JSON: &str = include_str!("protocol.json");

#[cfg(test)]
mod tests {
    use serde_json::Value;

    fn protocol() -> Value {
        serde_json::from_str(super::JSON).expect("protocol.json must be valid JSON")
    }

    #[test]
    fn protocol_reports_the_version_and_implemented_domains() {
        let protocol = protocol();
        assert_eq!(protocol["version"]["major"], "1");
        assert_eq!(protocol["version"]["minor"], "3");
        let domains = protocol["domains"].as_array().expect("domains array");
        assert!(!domains.is_empty(), "domains must not be empty");
        let names: Vec<&str> = domains.iter().filter_map(|domain| domain["domain"].as_str()).collect();
        for expected in ["Browser", "DOM", "Fetch", "Network", "Page", "Runtime", "Target"] {
            assert!(names.contains(&expected), "missing {expected} in {names:?}");
        }
    }

    #[test]
    fn protocol_lists_commands_and_events() {
        let protocol = protocol();
        let page = protocol["domains"].as_array().unwrap().iter()
            .find(|domain| domain["domain"] == "Page").expect("Page domain");
        let commands: Vec<&str> = page["commands"].as_array().unwrap().iter()
            .filter_map(|command| command["name"].as_str()).collect();
        assert!(commands.contains(&"navigate"), "{commands:?}");
        let events: Vec<&str> = page["events"].as_array().unwrap().iter()
            .filter_map(|event| event["name"].as_str()).collect();
        assert!(events.contains(&"loadEventFired"), "{events:?}");
    }

    #[test]
    fn protocol_names_are_unique() {
        let protocol = protocol();
        let mut domains = std::collections::HashSet::new();
        for domain in protocol["domains"].as_array().unwrap() {
            let name = domain["domain"].as_str().unwrap();
            assert!(domains.insert(name.to_string()), "duplicate domain {name}");
            for member in ["commands", "events"] {
                let mut seen = std::collections::HashSet::new();
                for entry in domain[member].as_array().into_iter().flatten() {
                    let member_name = entry["name"].as_str().unwrap();
                    assert!(seen.insert(member_name.to_string()), "duplicate {name}.{member_name}");
                }
            }
        }
    }
}
