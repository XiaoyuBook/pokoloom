//! EasyCon as one of the devices behind [`crate::port`]. Both sides share one
//! session, so changing sides needs a release but no new connection: reopening
//! the port might reset the board.
use super::{
    pad,
    session::{Event as SessionEvent, Lease, ReleaseResult, Session, State},
};
use crate::{
    device::{Device, Event, ManualView, Operation, Side},
    link::{Error, Io, WriteResult},
    manual::{ActionError, Capabilities, ControlMode, Desk, HostLink, StickPosition},
    policy::{Limits, PolicyError, Request, Route},
    port::Outcome,
};
use std::{sync::Arc, time::Duration};

pub(crate) struct EasyCon {
    session: Session,
    automation: bool,
    manual: bool,
    side: Side,
    lease: Option<Lease>,
    /// A person waits for the release that is running.
    operating: Option<Operation>,
    /// The other side waits for it.
    switching: bool,
}
impl EasyCon {
    pub const CAPABILITIES: Capabilities = pad::CAPABILITIES;
    pub fn stick(position: StickPosition) -> StickPosition {
        pad::nearest(position)
    }

    pub(crate) fn check_automation(route: Route, limits: Limits) -> Result<(), PolicyError> {
        if route != Route::Controller {
            return Err(PolicyError::WrongRoute);
        }
        Session::check_limits(limits)
    }

    pub fn new(
        automation: Option<(Route, Limits)>,
        desk: Option<Arc<Desk>>,
    ) -> Result<Self, PolicyError> {
        let limits = match automation {
            Some((route, limits)) => {
                Self::check_automation(route, limits)?;
                Some(limits)
            }
            None => None,
        };
        Ok(Self {
            automation: limits.is_some(),
            manual: desk.is_some(),
            session: Session::build(limits, desk)?,
            side: Side::Automation,
            lease: None,
            operating: None,
            switching: false,
        })
    }
    fn map_receipt(receipt: super::session::Receipt) -> crate::link::Receipt {
        crate::link::Receipt {
            generation: receipt.generation,
            action_id: receipt.action_id,
            first_active_frame_written_at: receipt.first_active_frame_written_at,
            release_frame_written_at: receipt.release_frame_written_at,
            release_result: match receipt.release_result {
                ReleaseResult::HostWritten => crate::link::StopResult::HostWritten,
                ReleaseResult::Unconfirmed => crate::link::StopResult::Unconfirmed,
            },
        }
    }
}
impl Device for EasyCon {
    fn is_stop_write(&self, id: u64) -> bool {
        self.session.is_stop_write(id)
    }
    fn cancel_unsubmitted_write(&mut self, id: u64) -> bool {
        self.session.cancel_unsubmitted_write(id)
    }
    fn start(&mut self, side: Side, now: Duration) -> Result<(), Error> {
        self.side = side;
        self.session.connect(now).map(|_| ())
    }
    /// Would open the port again, which is for the caller to decide.
    fn restartable(&self) -> bool {
        false
    }
    fn switch(&mut self, side: Side, _: Duration) -> bool {
        self.side = side;
        self.switching = true;
        // `Busy` is a release already on its way. `Closed` is a session that has
        // failed, which ends the connection and with it every wait.
        let _ = self.session.settle(false);
        true
    }
    fn supports(&self, side: Side) -> bool {
        match side {
            Side::Automation => self.automation,
            Side::Manual => self.manual,
        }
    }
    fn side(&self) -> Side {
        self.side
    }
    fn next_io(&mut self, now: Duration) -> Option<Io> {
        self.session.next_io(now)
    }
    fn open_delayed(&mut self, id: u64, by: Duration) {
        self.session.open_delayed(id, by)
    }
    fn on_open_result(&mut self, id: u64, opened: bool, now: Duration) {
        self.session.on_open_result(id, opened, now)
    }
    fn on_write_result(&mut self, id: u64, result: WriteResult, now: Duration) {
        self.session.on_write_result(id, result, now)
    }
    fn on_bytes(&mut self, link: u64, bytes: &[u8], from: Duration, _: Duration) {
        self.session.on_bytes(link, bytes, from)
    }
    fn read_failed(&mut self, link: u64, now: Duration) {
        self.session.read_failed(link, now)
    }
    fn disconnect(&mut self, link: u64) {
        self.session.disconnect(link)
    }
    fn stop(&mut self, now: Duration) {
        self.session.stop(self.session.generation(), now);
    }
    fn ready(&self) -> bool {
        self.session.state() == State::Ready && !self.switching
    }
    fn finished(&self) -> bool {
        matches!(
            self.session.state(),
            State::Disconnected | State::Stopped(_) | State::Invalid(_)
        )
    }
    fn next_event(&mut self) -> Option<Event> {
        while let Some(event) = self.session.next_event() {
            return Some(match event {
                SessionEvent::Ready => Event::Ready,
                SessionEvent::Finished(receipt) if self.session.state() == State::Ready => {
                    Event::Finished(Self::map_receipt(receipt), Outcome::Completed)
                }
                SessionEvent::Finished(receipt) => {
                    Event::Finished(Self::map_receipt(receipt), Outcome::Interrupted)
                }
                SessionEvent::Skipped(receipt) => {
                    Event::Finished(Self::map_receipt(receipt), Outcome::Skipped)
                }
                SessionEvent::Settled(released) => {
                    let Some(operation) = self.operating.take() else {
                        continue;
                    };
                    let up = self.session.state() == State::Ready;
                    Event::OperationDone(
                        (released && (up || operation == Operation::Neutralize))
                            .then_some(())
                            .ok_or(ActionError::Closed),
                    )
                }
                SessionEvent::Invalid(fault) => Event::Invalid(fault),
                SessionEvent::Stopped(result) => {
                    self.lease = None;
                    Event::Stopped(match result {
                        ReleaseResult::HostWritten => crate::link::StopResult::HostWritten,
                        ReleaseResult::Unconfirmed => crate::link::StopResult::Unconfirmed,
                    })
                }
            });
        }
        let arrived = self.switching && self.session.is_settled();
        self.switching &= !arrived;
        arrived.then_some(Event::Ready)
    }
    /// The board does not disclose it.
    fn report_period(&self) -> Option<Duration> {
        None
    }
    fn acquire(&mut self) -> Result<(), Error> {
        self.lease = Some(self.session.acquire()?);
        Ok(())
    }
    fn release(&mut self) -> Result<(), Error> {
        let lease = self.lease.take().ok_or(Error::StaleLease)?;
        self.session.release(&lease)
    }
    fn request(&mut self, request: Request, now: Duration) -> Result<u64, Error> {
        let lease = self.lease.as_ref().ok_or(Error::StaleLease)?;
        self.session.request(lease, request, now)
    }
    fn manual(&self) -> Option<ManualView> {
        (self.side == Side::Manual).then(|| ManualView {
            owned: self.session.is_owned_manually(),
            mode: ControlMode::Gamepad,
            host: HostLink::default(),
            held: self.session.written(),
            pointer_may_be_asleep: false,
        })
    }
    fn acquire_manual(&mut self) -> bool {
        // Input refused as `Busy` would be used up, so wait for the release to end.
        self.switching |= self.session.state() == State::Ready && !self.session.is_settled();
        !self.switching && self.session.acquire_manual()
    }
    fn operate(&mut self, operation: Operation, _: Duration) -> Result<(), ActionError> {
        let kept = match operation {
            Operation::Neutralize => false,
            Operation::Mode(ControlMode::Gamepad) => true,
            Operation::Mode(_) | Operation::Host(_) => return Err(ActionError::Unsupported),
        };
        self.session.settle(kept)?;
        self.operating = Some(operation);
        Ok(())
    }
}
