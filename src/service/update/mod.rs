/// The GitHub repository, `owner/name`, whose releases the updater checks, verifies and downloads.
/// Every updater URL is built from it, so moving the updater to another repository is this one line
/// (and `tag_signature::MAINTAINER_EMAILS` with `MAINTAINER_EMAIL` in `release.yml`, whoever signs
/// that repository's tags).
macro_rules! repository {
    () => {
        "rkhakov/degenview"
    };
}

pub mod archive;
pub mod check;
pub mod code_signature;
pub mod download;
pub mod install;
pub mod tag_signature;
