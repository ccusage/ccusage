#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_verify)]
enum Catalogue {
    LiteLlm,
    ModelsDev,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
/// A catalogue selected by an online report. The client cannot authorize its own URL.
///
/// ```compile_fail
/// use ccusage_core::pricing::CatalogueRequest;
/// fn unpack(request: CatalogueRequest) {
///     let CatalogueRequest(_) = request;
/// }
/// ```
pub struct CatalogueRequest(Catalogue);

impl CatalogueRequest {
    pub const fn url(&self) -> &'static str {
        match self.0 {
            Catalogue::LiteLlm => {
                "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json"
            }
            Catalogue::ModelsDev => "https://models.dev/api.json",
        }
    }
}

#[derive(Debug, Clone, Copy)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct ModelsDev(());

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct Refresh {
    pub(crate) litellm: CatalogueRequest,
    pub(crate) models_dev: ModelsDev,
}

#[cfg_attr(verus_keep_ghost, verus_spec(access =>
    ensures
        access.is_some() == !offline,
        match access {
            Some(grant) => grant.litellm.0 == Catalogue::LiteLlm,
            None => true,
        },
))]
pub(crate) const fn refresh_access(offline: bool) -> Option<Refresh> {
    if offline {
        None
    } else {
        Some(Refresh {
            litellm: CatalogueRequest(Catalogue::LiteLlm),
            models_dev: ModelsDev(()),
        })
    }
}

impl ModelsDev {
    #[cfg_attr(verus_keep_ghost, verus_spec(request =>
        ensures request.0 == Catalogue::ModelsDev,
    ))]
    pub(crate) const fn request(self) -> CatalogueRequest {
        CatalogueRequest(Catalogue::ModelsDev)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_online_reports_receive_refresh_access() {
        const OFFLINE: Option<Refresh> = refresh_access(true);
        const ONLINE: Option<Refresh> = refresh_access(false);
        assert!(OFFLINE.is_none());
        assert!(ONLINE.is_some());
    }
}
