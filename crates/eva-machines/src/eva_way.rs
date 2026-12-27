//! The way to the whole Eva on a saved computer: one loopback forward over the OpenSSH path that
//! computer already has. Its page and its answers go through it unread.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::forward::TunnelRecord;
use crate::host::MachineHost;
use crate::identity::target;
use crate::other_eva::Problem;
use crate::{MachineError, Machines};

/// Its own record, so it is never mixed up with a forward that the person or a model server uses.
/// The name begins like theirs, and removing the computer ends it with them.
pub(crate) const RECORD: &str = "tunnel-eva.json";

/// Where the Eva on another computer is opened on this one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Door {
    /// Its port here. It stays the same, because a browser keeps what belongs to a page by its port.
    pub port: u16,
    /// The port that Eva listens on there.
    pub there: u16,
    /// Until when an open page may use it, in seconds since 1970. A person opens it again after that.
    pub until: u64,
}

impl<H: MachineHost> Machines<H> {
    /// The computers whose Eva was opened here before.
    pub fn eva_doors(&self) -> Vec<(String, Door)> {
        let saved = self.labels();
        self.systems().into_iter().filter(|(host, _)| saved.contains_key(host)).filter_map(|(host, rec)| Some((host, rec.eva_door?))).collect()
    }

    /// Remember it. A computer that was removed in the meantime stays removed.
    pub fn set_eva_door(&self, host: &str, door: Door) -> Result<(), MachineError> {
        let clean = target(host)?;
        if !self.labels().contains_key(clean) {
            return Err(MachineError::Message(format!("No saved computer for '{clean}'.")));
        }
        self.mutate_system(clean, false, |rec| rec.eva_door = Some(door))
    }

    /// A port of this computer that leads to port `there` on `host`, `near` when it is free. What
    /// already runs is used again.
    pub fn open_eva_way(&self, host: &str, there: u16, near: u16) -> Result<u16, MachineError> {
        let record = self.folder(host)?.join(RECORD);
        if !self.host.file_exists(&record) {
            self.write_tunnel(&record, &TunnelRecord { port: Some(near), remote: Some(there), ..Default::default() })?;
        }
        self.forward(host, there, Some(RECORD))
    }

    /// Whether `near` still belongs to the ssh that Eva started for this.
    pub fn eva_way_holds(&self, host: &str, near: u16) -> bool {
        let Ok(folder) = self.folder(host) else { return false };
        let record = self.load_tunnel(&folder.join(RECORD));
        record.port == Some(near) && self.owned_tunnel(&record).is_some()
    }

    /// End it. The next page that needs it starts it again.
    pub fn close_eva_way(&self, host: &str) -> Result<(), MachineError> {
        match self.folder(host) {
            Ok(folder) if self.host.file_exists(&folder.join(RECORD)) => self.disconnect(host, Some(RECORD)),
            _ => Ok(()),
        }
    }

    /// Ask the Eva on `host` for a code that signs one page in: `eva other-eva --open`. The words of
    /// the command say what is wanted, because a key that may run only `eva other-eva` there must
    /// not get this. The answer is unchecked JSON.
    pub fn ask_to_open(&self, host: &str, timeout: Duration) -> Result<Value, Problem> {
        self.ask_eva(host, "other-eva --open", None, timeout, 16 * 1024)
    }

    /// Start the Eva that is installed on `host`: `eva service start`.
    pub fn start_eva(&self, host: &str, timeout: Duration) -> Result<bool, Problem> {
        let (code, _, _) = self.run_eva(host, "service start", None, timeout, 16 * 1024)?;
        Ok(code == 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::CommandOutput;
    use crate::tests::FakeHost;

    const HOST: &str = "demo@192.0.2.10";
    const DOOR: Door = Door { port: 24300, there: 4310, until: 1_700_000_000 };

    fn machines() -> Machines<FakeHost> {
        let machines = Machines::new("/eva-home", FakeHost::new());
        machines.save("gpu-box", HOST).unwrap();
        machines
    }

    #[test]
    fn a_door_is_kept_with_the_computer_and_goes_with_it() {
        let machines = machines();
        assert!(machines.eva_doors().is_empty());
        machines.set_eva_door(HOST, DOOR).unwrap();
        assert_eq!(machines.eva_doors(), [(HOST.to_string(), DOOR)]);
        machines.remove(HOST).unwrap();
        assert!(machines.eva_doors().is_empty());
        assert!(machines.set_eva_door(HOST, DOOR).is_err(), "a removed computer does not come back");
        assert!(!machines.systems().contains_key(HOST));
    }

    #[test]
    fn opening_and_starting_eva_there_are_fixed_commands() {
        let machines = machines();
        let says = |text: &str| machines.host.push_run(Ok(CommandOutput { exit_code: 0, stdout: text.into(), stderr: Vec::new() }));
        let ran = |words: &str| {
            let commands = machines.host.commands();
            let last = commands.last().unwrap();
            assert!(last.argv.last().unwrap().ends_with(words) && last.stdin.is_none(), "{:?}", last.argv);
        };
        says("{\"ok\":true}");
        assert_eq!(machines.ask_to_open(HOST, Duration::from_secs(5)).unwrap()["ok"], true);
        ran("exec eva other-eva --open'");
        says("started");
        assert_eq!(machines.start_eva(HOST, Duration::from_secs(5)), Ok(true));
        ran("exec eva service start'");
    }
}
