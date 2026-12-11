//! When VPN policy routing captures the ordinary source-address probe, consult the
//! main table independently. Never guess from a list of private addresses alone.

use serde_json::Value;
use std::net::Ipv4Addr;
use std::path::Path;

pub(super) fn resolve(
    source: Option<Ipv4Addr>,
    fallback: impl FnOnce() -> Option<Ipv4Addr>,
) -> Option<Ipv4Addr> {
    if source.is_some_and(super::is_cgnat) {
        fallback()
    } else {
        source
    }
}

#[cfg(target_os = "linux")]
pub(super) fn detect() -> Option<Ipv4Addr> {
    use std::process::{Command, Stdio};

    // Use fixed system paths and arguments. Failure leaves the VPN entry available.
    let ip = ["/usr/sbin/ip", "/usr/bin/ip", "/sbin/ip", "/bin/ip"]
        .into_iter()
        .find(|bin| Path::new(bin).is_file())?;
    let read = |args: &[&str]| -> Option<Value> {
        let out = Command::new(ip)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        serde_json::from_slice(&out.stdout).ok()
    };
    let routes = read(&["-j", "-4", "route", "show", "table", "main", "default"])?;
    let links = read(&["-j", "-d", "address", "show", "up"])?;
    select(&routes, &links, |dev| {
        physical_link(Path::new("/sys/class/net"), dev)
    })
}

fn physical_link(net: &Path, dev: &str) -> bool {
    let dir = net.join(dev);
    dir.join("device").is_dir()
        && !dir.join("master").exists()
        && !dir.join("bridge").exists()
        && std::fs::read_to_string(dir.join("type")).is_ok_and(|s| s.trim() == "1")
        && std::fs::read_to_string(dir.join("carrier")).is_ok_and(|s| s.trim() == "1")
}

fn select(routes: &Value, links: &Value, physical: impl Fn(&str) -> bool) -> Option<Ipv4Addr> {
    let links = links.as_array()?;
    let mut selected = None;
    for route in routes.as_array()? {
        if route["dst"] != "default" {
            continue;
        }
        // Multipath and nexthop objects do not specify a single outgoing interface.
        if route.get("nexthops").is_some() || route.get("nhid").is_some() {
            return None;
        }
        let dev = route["dev"].as_str()?;
        if dev.is_empty()
            || dev == "."
            || dev == ".."
            || !dev
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            || !physical(dev)
        {
            continue;
        }
        let link = links.iter().find(|l| l["ifname"] == dev)?;
        let flags = link["flags"].as_array()?;
        let has = |flag: &str| flags.iter().any(|f| f == flag);
        if link["operstate"] != "UP"
            || link["link_type"] != "ether"
            || !has("UP")
            || !has("LOWER_UP")
            || has("POINTOPOINT")
            || has("LOOPBACK")
            || has("SLAVE")
            || link.get("master").is_some()
            || link["linkinfo"].get("info_kind").is_some()
            || route["flags"]
                .as_array()
                .is_some_and(|flags| flags.iter().any(|f| f == "linkdown" || f == "dead"))
        {
            continue;
        }
        // A preferred source is usable only while assigned to that same live device.
        let source = route["prefsrc"].as_str()?;
        let ip: Ipv4Addr = source.parse().ok()?;
        if !ip.is_private()
            || !link["addr_info"].as_array()?.iter().any(|a| {
                a["family"] == "inet"
                    && a["scope"] == "global"
                    && a["local"] == source
                    && a["tentative"] != true
                    && a["deprecated"] != true
                    && a["dadfailed"] != true
                    && a["preferred_life_time"] != 0
            })
        {
            return None;
        }
        if selected.is_some_and(|previous| previous != (dev, ip)) {
            return None;
        }
        selected = Some((dev, ip));
    }
    selected.map(|(_, ip)| ip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn route(dev: &str, ip: &str) -> Value {
        json!({"dst":"default","dev":dev,"protocol":"dhcp","prefsrc":ip,"flags":[]})
    }

    fn link(dev: &str, ip: &str) -> Value {
        json!({
            "ifname":dev, "operstate":"UP", "link_type":"ether",
            "flags":["UP","LOWER_UP","BROADCAST","MULTICAST"],
            "addr_info":[{"family":"inet","local":ip,"scope":"global"}]
        })
    }

    #[test]
    fn linux_lan_preserves_normal_sources_and_only_probes_on_vpn() {
        let home = Some(Ipv4Addr::new(10, 0, 0, 8));
        let vpn = Some(Ipv4Addr::new(100, 64, 0, 8));
        assert_eq!(resolve(home, || panic!("ordinary route")), home);
        assert_eq!(resolve(None, || panic!("no route")), None);
        assert_eq!(resolve(vpn, || home), home);
        assert_eq!(resolve(vpn, || None), None);
    }

    #[test]
    fn linux_vpn_lan_requires_a_single_verified_default() {
        let ip = "10.0.0.8";
        let routes = json!([
            route("tunnel0", "100.64.0.8"),
            route("lan0", ip),
            route("lan0", ip)
        ]);
        let links = json!([link("lan0", ip), link("tunnel0", "100.64.0.8")]);
        assert_eq!(select(&routes, &links, |d| d == "lan0"), ip.parse().ok());
        assert_eq!(select(&routes, &links, |_| false), None);
        let routes = json!([route("lan0", ip), route("lan1", "10.0.1.8")]);
        let links = json!([link("lan0", ip), link("lan1", "10.0.1.8")]);
        assert_eq!(select(&routes, &links, |_| true), None);
        assert_eq!(
            select(&json!([{"dst":"default","nexthops":[]}]), &links, |_| true),
            None
        );
        assert_eq!(
            select(&json!([route("../other", ip)]), &links, |_| panic!(
                "path traversal"
            )),
            None
        );
        assert_eq!(select(&Value::Null, &links, |_| true), None);
    }

    #[test]
    fn linux_vpn_lan_excludes_virtual_down_and_stale_sources() {
        let ip = "10.0.0.8";
        let routes = json!([route("lan0", ip)]);
        for kind in ["bridge", "tun", "veth", "wireguard", "vlan", "dummy"] {
            let mut l = link("lan0", ip);
            l["linkinfo"] = json!({"info_kind":kind});
            assert_eq!(select(&routes, &json!([l]), |_| true), None);
        }
        for (key, value) in [
            ("operstate", json!("DOWN")),
            ("master", json!("br0")),
            ("link_type", json!("none")),
            ("flags", json!(["UP"])),
            ("flags", json!(["UP", "LOWER_UP", "POINTOPOINT"])),
            ("addr_info", json!([])),
        ] {
            let mut l = link("lan0", ip);
            l[key] = value;
            assert_eq!(select(&routes, &json!([l]), |_| true), None);
        }
        for source in ["100.64.0.1", "192.0.2.1", "127.0.0.1", "169.254.1.1", "::1"] {
            assert_eq!(
                select(
                    &json!([route("lan0", source)]),
                    &json!([link("lan0", source)]),
                    |_| true
                ),
                None
            );
        }
        assert_eq!(
            select(&routes, &json!([link("lan0", "10.0.0.9")]), |_| true),
            None
        );
        let mut l = link("lan0", ip);
        l["addr_info"][0]["deprecated"] = json!(true);
        assert_eq!(select(&routes, &json!([l]), |_| true), None);
    }

    #[test]
    fn linux_vpn_lan_checks_device_carrier_and_bridge_membership() {
        let tmp = crate::tests::TempDir::new("net");
        let dir = tmp.0.join("lan0");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("type"), "1\n").unwrap();
        std::fs::write(dir.join("carrier"), "1\n").unwrap();
        assert!(!physical_link(&tmp.0, "lan0"));
        std::fs::create_dir(dir.join("device")).unwrap();
        assert!(physical_link(&tmp.0, "lan0"));
        std::fs::write(dir.join("carrier"), "0\n").unwrap();
        assert!(!physical_link(&tmp.0, "lan0"));
        std::fs::write(dir.join("carrier"), "1\n").unwrap();
        std::fs::create_dir(dir.join("master")).unwrap();
        assert!(!physical_link(&tmp.0, "lan0"));
    }
}
