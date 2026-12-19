use std::{net::Ipv4Addr, time::Duration};

use futures_util::{SinkExt, StreamExt};
use reqwest::{
    header::{HeaderValue, CONTENT_TYPE, COOKIE, SET_COOKIE},
    Client, Response, StatusCode, Url,
};
use serde::de::DeserializeOwned;
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{
    client_async_tls_with_config,
    tungstenite::{
        client::IntoClientRequest,
        protocol::{frame::coding::CloseCode, WebSocketConfig},
        Error as WsError, Message,
    },
    MaybeTlsStream, WebSocketStream,
};

use crate::{
    config::LyricsAuthMode,
    security::lyrics::{CredentialScope, Secret},
};

const MAX_PAYLOAD: usize = 1024 * 1024;
pub(super) const IO_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Raw URLs, bodies, headers and library errors never leave this module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    UnsafeOrigin,
    Authentication,
    MissingBot,
    SelectBot,
    Timeout,
    Transport,
    Protocol,
}

impl Failure {
    pub(super) fn http(status: StatusCode) -> Result<(), Self> {
        match status.as_u16() {
            200..=299 => Ok(()),
            401 | 403 => Err(Self::Authentication),
            404 => Err(Self::MissingBot),
            _ => Err(Self::Transport),
        }
    }

    pub(super) fn ws(error: WsError) -> Self {
        match error {
            WsError::Http(response) => Self::http(response.status())
                .err()
                .unwrap_or(Self::Protocol),
            WsError::Capacity(_) | WsError::Protocol(_) | WsError::Utf8(_) => Self::Protocol,
            _ => Self::Transport,
        }
    }

    pub(super) fn close(code: Option<CloseCode>) -> Self {
        if code == Some(CloseCode::Policy) {
            Self::Authentication
        } else {
            Self::Transport
        }
    }

    fn reqwest(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else {
            Self::Transport
        }
    }
}

pub(super) struct Transport {
    client: Client,
    scope: CredentialScope,
}

impl Transport {
    pub(super) fn new(scope: CredentialScope) -> Result<Self, Failure> {
        let origin = &scope.origin;
        let local_name = origin.domain() == Some("localhost");
        let loopback_ip = origin.host_str().is_some_and(|host| {
            host.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
        });
        if origin.scheme() != "https" && !local_name && !loopback_ip {
            return Err(Failure::UnsafeOrigin);
        }
        let mut builder = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(IO_TIMEOUT);
        if local_name {
            // Pin localhost instead of trusting mutable DNS resolution for cleartext credentials.
            builder = builder.resolve("localhost", (Ipv4Addr::LOCALHOST, 0).into());
        }
        let client = builder.build().map_err(Failure::reqwest)?;
        Ok(Self { client, scope })
    }

    fn endpoint(&self, segments: &[&str], platform: Option<&str>) -> Result<Url, Failure> {
        // WHATWG URL construction would silently remove dot segments.
        if segments
            .iter()
            .any(|segment| matches!(*segment, "." | ".."))
        {
            return Err(Failure::Protocol);
        }
        let mut url = self.scope.origin.clone();
        url.path_segments_mut()
            .map_err(|_| Failure::Protocol)?
            .clear()
            .extend(segments.iter().copied());
        if let Some(platform) = platform {
            url.query_pairs_mut().append_pair("platform", platform);
        }
        Ok(url)
    }

    fn header(&self, token: &Secret) -> Result<(&'static str, HeaderValue), Failure> {
        if !token.valid_token(self.scope.mode) {
            return Err(Failure::Authentication);
        }
        let mut value = match self.scope.mode {
            LyricsAuthMode::ApiKey => HeaderValue::from_str(token.as_str()),
            LyricsAuthMode::Session => {
                let cookie = Secret::from_string(format!("tsmb_session={}", token.as_str()));
                HeaderValue::from_str(cookie.as_str())
            }
        }
        .map_err(|_| Failure::Authentication)?;
        value.set_sensitive(true);
        let name = match self.scope.mode {
            LyricsAuthMode::ApiKey => "x-api-key",
            LyricsAuthMode::Session => "cookie",
        };
        Ok((name, value))
    }

    pub(super) async fn get<T: DeserializeOwned>(
        &self,
        segments: &[&str],
        platform: Option<&str>,
        token: &Secret,
    ) -> Result<T, Failure> {
        let (name, value) = self.header(token)?;
        let response = self
            .client
            .get(self.endpoint(segments, platform)?)
            .header(name, value)
            .send()
            .await
            .map_err(Failure::reqwest)?;
        Failure::http(response.status())?;
        let bytes = read_body(response).await?;
        serde_json::from_slice(&bytes).map_err(|_| Failure::Protocol)
    }

    pub(super) async fn login(
        &self,
        username: &Secret,
        password: &Secret,
    ) -> Result<Secret, Failure> {
        if self.scope.mode != LyricsAuthMode::Session
            || username.as_str().is_empty()
            || username.as_str().len() > 512
            || password.as_str().is_empty()
            || password.as_str().len() > 4096
        {
            return Err(Failure::Authentication);
        }
        #[derive(serde::Serialize)]
        struct Login<'a> {
            username: &'a str,
            password: &'a str,
        }
        let body = serde_json::to_vec(&Login {
            username: username.as_str(),
            password: password.as_str(),
        })
        .map_err(|_| Failure::Protocol)?;
        let response = self
            .client
            .post(self.endpoint(&["api", "session", "login"], None)?)
            .header(CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .map_err(Failure::reqwest)?;
        Failure::http(response.status())?;
        let mut cookies = response
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|value| {
                value
                    .to_str()
                    .ok()?
                    .split(';')
                    .next()?
                    .strip_prefix("tsmb_session=")
            });
        let token = Secret::from_string(cookies.next().ok_or(Failure::Authentication)?.into());
        if cookies.next().is_some() || !token.valid_token(self.scope.mode) {
            return Err(Failure::Authentication);
        }
        Ok(token)
    }

    pub(super) async fn open_socket(&self, token: &Secret) -> Result<Socket, Failure> {
        timeout(IO_TIMEOUT, async {
            let mut url = self.endpoint(&["ws"], None)?;
            let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
            url.set_scheme(scheme).map_err(|_| Failure::Protocol)?;
            let (name, cookie) = self.header(token)?;
            if name != COOKIE.as_str() {
                return Err(Failure::Authentication);
            }
            let mut request = url.as_str().into_client_request().map_err(Failure::ws)?;
            request.headers_mut().insert(COOKIE, cookie);
            let host = url.host_str().ok_or(Failure::Protocol)?;
            let host = if host == "localhost" {
                "127.0.0.1"
            } else {
                host.trim_matches(['[', ']'])
            };
            let port = url.port_or_known_default().ok_or(Failure::Protocol)?;
            let tcp = TcpStream::connect((host, port))
                .await
                .map_err(|_| Failure::Transport)?;
            let config = WebSocketConfig::default()
                .max_message_size(Some(MAX_PAYLOAD))
                .max_frame_size(Some(MAX_PAYLOAD));
            let (socket, _) = client_async_tls_with_config(request, tcp, Some(config), None)
                .await
                .map_err(Failure::ws)?;
            Ok(socket)
        })
        .await
        .map_err(|_| Failure::Timeout)?
    }
}

pub(super) async fn read_socket(socket: &mut Socket) -> Result<Message, Failure> {
    match socket.next().await {
        Some(Ok(Message::Close(frame))) => Err(Failure::close(frame.map(|frame| frame.code))),
        Some(Ok(message)) => Ok(message),
        Some(Err(error)) => Err(Failure::ws(error)),
        None => Err(Failure::Transport),
    }
}

pub(super) async fn ping(socket: &mut Socket, nonce: u64) -> Result<(), Failure> {
    timeout(
        IO_TIMEOUT,
        socket.send(Message::Ping(nonce.to_be_bytes().to_vec().into())),
    )
    .await
    .map_err(|_| Failure::Timeout)?
    .map_err(Failure::ws)
}

async fn read_body(mut response: Response) -> Result<Vec<u8>, Failure> {
    if response
        .content_length()
        .is_some_and(|len| len > MAX_PAYLOAD as u64)
    {
        return Err(Failure::Protocol);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(Failure::reqwest)? {
        if chunk.len() > MAX_PAYLOAD - bytes.len() {
            return Err(Failure::Protocol);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
