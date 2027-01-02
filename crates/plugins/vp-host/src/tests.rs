use super::*;
use vp_policy::{Protection, SourceFacts};

fn session(deadline: Instant) -> (Candidate, OutputGate) {
    let (gate, issuer, _) = OutputGate::bind();
    let policy = Arc::new(Policy::new(
        SourceFacts {
            protection: Protection::Clear,
            paused: false,
            excluded: false,
            temporary: false,
        },
        1,
    ));
    let c = Candidate::until(
        CandidateKey {
            id: 1,
            run: 2,
            input_rev: 3,
            grant_epoch: 1,
            revision: 4,
        },
        OutputData::Text("held".into()),
        Outputs {
            copy: true,
            save: true,
            history: false,
        },
        None,
        issuer,
        policy,
        deadline,
    )
    .unwrap();
    (c, gate)
}

#[test]
fn boundary_is_exclusive_even_before_timer_dispatch() {
    let expires = Instant::now() + CANDIDATE_TTL;
    let (c, _) = session(expires);
    let slot = c.session.slot.lock().unwrap();
    assert_eq!(
        c.session.check_at(&slot, expires - Duration::from_nanos(1)),
        Ok(AccessMode::Durable)
    );
    assert_eq!(
        c.session.check_at(&slot, expires),
        Err(fault(FaultCode::Timeout))
    );
}

#[test]
fn a_ticket_cannot_replace_the_approved_data_target_or_adapter() {
    let (c, gate) = session(Instant::now() + CANDIDATE_TTL);
    let (other, _, _) = OutputGate::bind();
    let attempt = c.begin(false).unwrap();
    let issue = || attempt.issue(Destination::Save(1)).unwrap();
    let (ticket, _) = issue();
    let changed = Arc::new(OutputData::Text("other".into()));
    assert!(gate
        .consume(ticket, &changed, Destination::Save(1), c.expires(), None)
        .is_err());
    let (ticket, data) = issue();
    assert!(gate
        .consume(ticket, &data, Destination::Save(2), c.expires(), None)
        .is_err());
    let (ticket, data) = issue();
    assert!(other
        .consume(ticket, &data, Destination::Save(1), c.expires(), None)
        .is_err());
}

#[test]
fn ttl_releases_the_only_blob_without_a_click() {
    assert_eq!(CANDIDATE_TTL, Duration::from_secs(120));
    let expires = Instant::now() + Duration::from_millis(100);
    let (c, _) = session(expires);
    assert_eq!(c.expires(), expires);
    let weak = Arc::downgrade(c.session.slot.lock().unwrap().data.as_ref().unwrap());
    let bound = expires + Duration::from_secs(3);
    while weak.strong_count() != 0 && Instant::now() < bound {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(Instant::now() >= expires);
    assert_eq!(weak.strong_count(), 0);
    assert_eq!(c.state(), State::Purged);
    assert!(matches!(c.begin(false),Err(e) if e.code==FaultCode::Timeout));
}

#[test]
fn close_and_policy_change_purge_immediately_even_with_a_live_attempt() {
    for revoke in [true, false] {
        let (c, _) = session(Instant::now() + CANDIDATE_TTL);
        let weak = Arc::downgrade(c.session.slot.lock().unwrap().data.as_ref().unwrap());
        let attempt = c.begin(false).unwrap();
        if revoke {
            c.session.policy.update(SourceFacts {
                protection: Protection::Clear,
                paused: true,
                excluded: false,
                temporary: false,
            })
        } else {
            c.close()
        }
        assert_eq!(weak.strong_count(), 0);
        assert!(attempt.issue(Destination::Save(7)).is_err());
        drop(attempt);
        assert_eq!(c.state(), State::Purged);
    }
}

#[test]
fn abandoned_ticket_cannot_be_consumed_during_another_attempt() {
    let (c, gate) = session(Instant::now() + CANDIDATE_TTL);
    let (old, data) = c.begin(false).unwrap().issue(Destination::Save(1)).unwrap();
    let _next = c.begin(false).unwrap();
    assert!(gate
        .consume(old, &data, Destination::Save(1), c.expires(), None)
        .is_err());
}
