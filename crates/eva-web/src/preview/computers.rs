//! Example computers to connect to. Nothing here connects anywhere. Words in the address choose
//! what happens: `off`, `asleep`, `unknown`, `changed` and `keyonly`. Any other computer shows its
//! key first and then wants a password, which is right unless it is `wrong`.
use serde_json::{json, Value};

const PRINT: &str = "SHA256:Xk3v9m2QeT7yLw0RzN5bHc8sJd1fGa4uPo6iKt9EvAw";

pub(super) fn answer(what: &str, sent: &Value, machines: &mut Vec<Value>) -> (&'static str, Value) {
    let given = |key: &str| sent[key].as_str().unwrap_or_default().trim().to_string();
    let target = given("target");
    let at = machines.iter().position(|m| m["target"] == target.as_str());
    match (what, at) {
        ("connect", _) => connect(sent, machines),
        ("together", _) => ("200 OK", together(sent, machines)),
        ("look", _) => ("200 OK", json!({"found": [
            {"name": "gpu-room", "address": "gpu-room", "from": "ssh", "detail": "192.0.2.40"},
            {"name": "studio-mac", "address": "studio-mac.example.ts.net", "from": "tailscale", "detail": "macOS", "online": true},
            {"name": "old-laptop", "address": "old-laptop.example.ts.net", "from": "tailscale", "detail": "Windows", "online": false}
        ]})),
        ("rename", Some(at)) => {
            machines[at]["name"] = json!(given("name"));
            ("200 OK", json!({"ok": true}))
        }
        ("remove", Some(at)) => {
            machines.remove(at);
            ("200 OK", json!({"ok": true, "note": null}))
        }
        _ => ("400 Bad Request", json!({"error": "No saved computer has this address.", "code": "bad_request"})),
    }
}

/// The saved computers that answer know this one after the yes.
fn together(sent: &Value, machines: &[Value]) -> Value {
    let way = if sent["stamp"].is_string() { "works" } else { "missing" };
    let names: Vec<&Value> = machines.iter().filter(|m| m["last_check"]["reachable"] == true).map(|m| &m["name"]).collect();
    let mut links = Vec::new();
    for name in &names {
        links.push(json!({"from": "laptop", "to": name, "way": "works"}));
        links.push(json!({"from": name, "to": "laptop", "way": way}));
    }
    let computers: Vec<Value> = names.iter().map(|name| json!({"name": name})).collect();
    json!({"here": "laptop", "computers": computers, "links": links, "stamp": "example",
        "means": "Eva adds one key for each direction. After that every one of these computers opens the others, so keep each of them locked."})
}

fn connect(sent: &Value, machines: &mut Vec<Value>) -> (&'static str, Value) {
    let given = |key: &str| sent[key].as_str().unwrap_or_default().trim().to_string();
    let (address, user) = (given("address"), given("user"));
    if address.is_empty() {
        return ("400 Bad Request", json!({"error": "Write the address of the computer: its name or its IP address.", "code": "bad_request"}));
    }
    let target = if user.is_empty() || address.contains('@') { address } else { format!("{user}@{address}") };
    let (user, place) = target.split_once('@').unwrap_or(("user", &target));
    let says = |state: &str, text: String| json!({"state": state, "text": text, "target": target, "user": user, "windows": false});
    let step = if place.contains("off") {
        says("ssh_off", format!("{place} is on, but SSH is switched off there."))
    } else if place.contains("asleep") {
        says("no_answer", format!("{place} does not answer."))
    } else if place.contains("unknown") {
        says("name_not_found", format!("No computer named {place} was found. Check the spelling, or use its IP address."))
    } else if place.contains("changed") {
        let mut step = says("changed_key", format!("{place} shows another key than before. It can be another computer, or its system was installed again. Eva stopped here and sent no password. If you know the reason, run this command on this computer and try again."));
        step["command"] = json!(format!("ssh-keygen -R {place}"));
        step
    } else if sent["confirmed"] != PRINT && sent["again"] != true {
        let mut step = says("new_key", format!("This is the key {place} shows. Run the command there and compare the two."));
        step["fingerprint"] = json!(PRINT);
        step["command"] = json!("ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub");
        step
    } else if sent["line"] == true || place.contains("keyonly") {
        let lead = if place.contains("keyonly") { format!("{place} takes no passwords. ") } else { String::new() };
        let mut step = says("line", format!("{lead}Go to {place}, not this computer (laptop): open a terminal as {user}, paste this one line and press Enter."));
        step["on"] = json!(place);
        step["program"] = json!("a terminal");
        step["line"] = json!("mkdir -p ~/.ssh && echo 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIExampleExampleExampleExampleExampleExample0 eva' >> ~/.ssh/authorized_keys");
        step
    } else if sent["password"] == "wrong" {
        says("wrong_password", format!("{place} did not accept this password for {user}. Check the user name and the password."))
    } else if sent["password"].is_string() {
        let name = given("name");
        let name = if name.is_empty() { place.split('.').next().unwrap_or(place).to_string() } else { name };
        let machine = json!({
            "name": name, "target": target, "require_pq_kex": false, "system": "Ubuntu 26.04 LTS", "os": "posix",
            "pair_command": format!("eva machines pair {name}"),
            "last_check": {"checked_at": "2026-12-03T16:41:00Z", "reachable": true, "kex_algorithm": "mlkem768x25519-sha256", "pq_kex": true}
        });
        machines.retain(|m| m["target"] != target.as_str());
        machines.push(machine.clone());
        let mut step = says("connected", "Signed in.".into());
        step["machine"] = machine;
        step
    } else {
        says("sign_in", format!("{place} needs a password once. Eva adds its own key there and then forgets the password."))
    };
    ("200 OK", step)
}
