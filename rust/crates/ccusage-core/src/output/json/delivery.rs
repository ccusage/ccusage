#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum Destination<'a> {
    Stdout,
    Jq(&'a str),
}

#[cfg_attr(verus_keep_ghost, verus_spec(destination =>
    ensures
        destination.is_none() == (!json && filter.is_none()),
        (destination == Some(Destination::Stdout)) == (json && filter.is_none()),
        filter.is_some() ==> destination == Some(Destination::Jq(filter.unwrap())),
))]
pub(crate) const fn route(json: bool, filter: Option<&str>) -> Option<Destination<'_>> {
    match filter {
        Some(query) => Some(Destination::Jq(query)),
        None if json => Some(Destination::Stdout),
        None => None,
    }
}

#[cfg(verus_keep_ghost)]
#[verus_verify]
pub(crate) enum Output {
    Original,
    Redacted,
    Delivered(bool, Option<Seq<char>>, bool),
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) trait Report: Sized {
    type Error;

    #[cfg(verus_keep_ghost)]
    verus! {
        uninterp spec fn output(&self) -> Output;
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(
        requires old(self).output() == Output::Original,
        ensures final(self).output() == Output::Redacted,
    ))]
    fn redact(&mut self);

    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        requires !(old(request).report.output() is Delivered),
        ensures final(request).report.output() == Output::Delivered(
            old(request).report.output() == Output::Redacted, None, result.is_ok()),
    ))]
    fn stdout(request: &mut Prepared<'_, Self>) -> Result<(), Self::Error>;

    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        requires !(old(request).report.output() is Delivered),
        ensures final(request).report.output() == Output::Delivered(
            old(request).report.output() == Output::Redacted, Some(filter@), result.is_ok()),
    ))]
    fn jq(request: &mut Prepared<'_, Self>, filter: &str) -> Result<(), Self::Error>;
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct Prepared<'a, R> {
    report: R,
    destination: Destination<'a>,
}

impl<R> Prepared<'_, R> {
    pub(crate) fn report(&self) -> &R {
        &self.report
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(request =>
    requires report.output() == Output::Original,
    ensures
        request.destination == destination,
        request.report.output() == if no_cost { Output::Redacted } else { Output::Original },
        !no_cost ==> request.report == report,
))]
pub(crate) fn prepare<R: Report>(
    mut report: R,
    no_cost: bool,
    destination: Destination<'_>,
) -> Prepared<'_, R> {
    if no_cost {
        report.redact();
    }
    Prepared {
        report,
        destination,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(result =>
    requires !(old(request).report.output() is Delivered),
    ensures final(request).report.output() == Output::Delivered(
        old(request).report.output() == Output::Redacted,
        match old(request).destination {
            Destination::Stdout => None,
            Destination::Jq(query) => Some(query@),
        },
        result.is_ok(),
    ),
))]
pub(crate) fn emit<R: Report>(request: &mut Prepared<'_, R>) -> Result<(), R::Error> {
    match request.destination {
        Destination::Stdout => R::stdout(request),
        Destination::Jq(filter) => R::jq(request, filter),
    }
}

#[cfg(test)]
mod tests {
    use super::{Destination, route};

    #[test]
    fn only_a_filter_selects_a_process() {
        assert!(route(false, None).is_none());
        assert!(matches!(route(true, None), Some(Destination::Stdout)));
        for json in [true, false] {
            assert!(matches!(route(json, Some(".")), Some(Destination::Jq("."))));
            assert!(matches!(route(json, Some("")), Some(Destination::Jq(""))));
        }
    }
}
