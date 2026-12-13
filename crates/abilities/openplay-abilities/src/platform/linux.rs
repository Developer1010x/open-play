//! Linux implementations, through XDG desktop portals.

use std::future::Future;
use std::time::Duration;

use ashpd::desktop::open_uri::OpenFileRequest;
use ashpd::desktop::ResponseError;
use url::Url;

use super::{check_link_url, ServiceError, UrlOpener};

/// The portal may show a chooser; nobody waits for it for ever.
const PORTAL_TIMEOUT: Duration = Duration::from_secs(120);

/// Opens `http`/`https` links with the XDG OpenURI portal, which hands them to
/// the person's default browser. Must be called inside a tokio runtime.
///
/// Tier 3 (a real desktop) has not been run for this.
#[derive(Debug, Default, Clone, Copy)]
pub struct PortalUrlOpener;

impl UrlOpener for PortalUrlOpener {
    fn open_url(&self, url: &Url) -> impl Future<Output = Result<(), ServiceError>> + Send {
        let url = url.clone();
        async move {
            check_link_url(&url)?;
            let request =
                tokio::time::timeout(PORTAL_TIMEOUT, OpenFileRequest::default().send_uri(&url))
                    .await
                    .map_err(|_| ServiceError::TimedOut)?
                    .map_err(portal_error)?;
            request.response().map_err(portal_error)
        }
    }
}

/// A typed match: the text of the error is not a contract. The portal's own
/// error text is dropped, because a portal may quote the link back in it.
fn portal_error(e: ashpd::Error) -> ServiceError {
    match e {
        ashpd::Error::Response(ResponseError::Cancelled) => ServiceError::Refused,
        ashpd::Error::PortalNotFound(_) => {
            ServiceError::Failed("this desktop has no OpenURI portal".to_string())
        }
        _ => ServiceError::Failed("the OpenURI portal failed".to_string()),
    }
}
