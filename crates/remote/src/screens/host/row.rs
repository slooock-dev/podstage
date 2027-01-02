//! The buttons of the sign-in page, the pointer's ids of them and the focus
//! among them.

use std::net::SocketAddrV4;

use podstage_proto::api::Hello;
use podstage_sdlui::Id;

use super::{HOSTS_SHOWN, Host};
use crate::discover::Found;

/// The pointer's id of each row. An id names one row whatever the page lists,
/// so a list that changes under a press never turns it into another row's.
const ADDRESS_ID: Id = 0;
const CODE_ID: Id = ADDRESS_ID + 1;
const DEVICE_ID: Id = CODE_ID + 1;
const SIGN_IN_ID: Id = DEVICE_ID + 1;
const REQUEST_ID: Id = SIGN_IN_ID + 1;
const LEAVE_ID: Id = REQUEST_ID + 1;
/// Set in a found host's id over its address and port, which keeps the cards
/// apart from the ids above.
const FOUND_ID: u64 = 1 << 48;
const _: () = assert!(Id::BITS == u64::BITS);

/// A button of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    /// The card of the host announced there.
    Found(SocketAddrV4),
    Address,
    Code,
    Device,
    SignIn,
    Request,
    Leave,
}

impl Row {
    pub(super) fn id(self) -> Id {
        match self {
            Row::Found(at) => found_id(at),
            Row::Address => ADDRESS_ID,
            Row::Code => CODE_ID,
            Row::Device => DEVICE_ID,
            Row::SignIn => SIGN_IN_ID,
            Row::Request => REQUEST_ID,
            Row::Leave => LEAVE_ID,
        }
    }
}

/// The pointer's id of the card of the host announced at `at`.
pub(in crate::screens) fn found_id(at: SocketAddrV4) -> Id {
    (FOUND_ID | u64::from(at.ip().to_bits()) << 16 | u64::from(at.port())) as Id
}

/// What tells one found host from another, as the search does.
pub(in crate::screens) fn at(host: &Found) -> SocketAddrV4 {
    SocketAddrV4::new(host.address, host.port)
}

impl Host {
    pub fn rows(&self) -> Vec<Row> {
        let cards = self.hosts.iter().take(HOSTS_SHOWN);
        let mut rows: Vec<Row> = cards.map(|h| Row::Found(at(h))).collect();
        rows.extend([Row::Address, Row::Code, Row::Device, Row::SignIn]);
        if self.takes_requests {
            rows.push(Row::Request);
        }
        rows.push(Row::Leave);
        rows
    }

    /// The found host announced at `address`.
    pub(in crate::screens) fn found(&self, address: SocketAddrV4) -> Option<&Found> {
        self.hosts.iter().find(|h| at(h) == address)
    }

    pub(in crate::screens) fn set_hosts(&mut self, hosts: Vec<Found>) {
        let selected = self.rows().get(self.focus).copied();
        self.hosts = hosts;
        self.refocus(selected);
    }

    fn refocus(&mut self, row: Option<Row>) {
        let rows = self.rows();
        self.focus = row
            .and_then(|r| rows.iter().position(|x| *x == r))
            // A row that is gone never leaves its focus to Cancel or Quit.
            .unwrap_or_else(|| self.focus.min(rows.len() - 2));
    }

    /// The answer about the hello of `address`.
    pub(in crate::screens) fn probed(&mut self, address: &str, hello: Option<&Hello>) {
        if address != self.address {
            return;
        }
        let selected = self.rows().get(self.focus).copied();
        self.takes_requests = hello.is_some_and(|h| h.product == "podstage" && h.access_requests);
        self.refocus(selected);
    }

    pub(in crate::screens) fn point(&mut self, id: Id) {
        match &mut self.entry {
            Some((_, field)) => field.point(id),
            None => {
                let at = self.rows().iter().position(|r| r.id() == id);
                self.missed = at.is_none();
                self.focus = at.unwrap_or(self.focus);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(last: u8) -> Found {
        Found {
            name: "podstage".to_owned(),
            address: std::net::Ipv4Addr::new(192, 168, 1, last),
            port: 47800,
        }
    }

    #[test]
    fn test_the_focus_follows_its_host_across_a_new_list() {
        podstage_testkit::covers!("F-CLT-02");
        let mut page = Host::default();
        page.set_hosts(vec![found(50), found(51)]);
        page.focus = 1;
        page.set_hosts(vec![found(52), found(50), found(51)]);
        assert_eq!(page.rows()[page.focus], Row::Found(at(&found(51))));
    }
}
