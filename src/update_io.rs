//! Windows HTTPS transport for public release metadata and assets.

#[cfg(windows)]
mod windows {
    use std::io::Read;
    use std::sync::mpsc::{self, Receiver};

    use crate::update::DownloadAsset;
    use crate::update::install::InstallFailure;
    use crate::update::install_io::{DownloadPolicy, DownloadTransport};
    use crate::update::{
        CheckFailure, ReleaseNotice, ReleaseTransport, RequestSpec, Response, check_with,
    };

    pub struct HttpTransport;

    impl ReleaseTransport for HttpTransport {
        fn get(&mut self, request: RequestSpec) -> Result<Response, CheckFailure> {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .https_only(true)
                .max_redirects(10)
                .user_agent("OpenUT")
                .accept_encoding("")
                .proxy(None)
                .http_status_as_error(false)
                .timeout_connect(Some(request.connect_timeout))
                .timeout_global(Some(request.total_timeout))
                .build()
                .into();
            let mut get = agent.get(request.url);
            for (key, value) in request.headers {
                get = get.header(key, value);
            }
            let response = get.call().map_err(check_error)?;
            let status = response.status().as_u16();
            if status != 200 {
                return Ok(Response {
                    status,
                    bytes: Vec::new(),
                });
            }
            let mut bytes = Vec::new();
            response
                .into_body()
                .into_reader()
                .take(request.response_limit as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|error| {
                    if error.kind() == std::io::ErrorKind::TimedOut
                        || error
                            .get_ref()
                            .and_then(|inner| inner.downcast_ref::<ureq::Error>())
                            .is_some_and(|inner| matches!(inner, ureq::Error::Timeout(_)))
                    {
                        CheckFailure::Timeout
                    } else {
                        CheckFailure::Connection
                    }
                })?;
            Ok(Response { status, bytes })
        }
    }

    impl DownloadTransport for HttpTransport {
        fn open(
            &mut self,
            asset: &DownloadAsset,
            policy: DownloadPolicy,
        ) -> Result<Box<dyn Read + Send>, InstallFailure> {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .https_only(policy.https_only)
                .max_redirects(policy.max_redirects)
                .user_agent("OpenUT")
                .accept_encoding("")
                .proxy(None)
                .timeout_connect(Some(policy.connect_timeout))
                .timeout_recv_response(Some(policy.response_timeout))
                .timeout_recv_body(Some(policy.body_timeout))
                .timeout_per_read(Some(policy.per_read_timeout))
                .build()
                .into();
            let response = agent
                .get(&asset.url)
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .header("User-Agent", "OpenUT")
                .call()
                .map_err(|_| InstallFailure::Download)?;
            if response.status().as_u16() != 200 {
                return Err(InstallFailure::Download);
            }
            Ok(Box::new(response.into_body().into_reader()))
        }
    }

    fn check_error(error: ureq::Error) -> CheckFailure {
        match error {
            ureq::Error::Timeout(_) => CheckFailure::Timeout,
            ureq::Error::StatusCode(status) => CheckFailure::Http(status),
            _ => CheckFailure::Connection,
        }
    }

    pub fn start_check(
        current: String,
        beta: bool,
    ) -> Receiver<Result<Option<ReleaseNotice>, CheckFailure>> {
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(check_with(true, &current, beta, &mut HttpTransport));
        });
        receive
    }
}

#[cfg(windows)]
pub use windows::{HttpTransport, start_check};
