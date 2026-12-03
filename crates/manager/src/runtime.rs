use crate::{config::Settings, store::Store};
use anyhow::Result;
use axum::{
	Router,
	extract::{ConnectInfo, Request, State},
	http::{HeaderValue, StatusCode, header},
	middleware::{self, Next},
	response::{IntoResponse, Response},
	routing::get,
};
use clap::Parser;
use std::{
	net::{IpAddr, SocketAddr},
	path::PathBuf,
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::Duration,
};
use tokio::sync::RwLock;
use tower::ServiceExt;

#[derive(Parser)]
#[command(name = "hoodmin", version, about = "Hoodmin VPN yönetim hizmeti")]
struct Args {
	#[arg(long,default_value=crate::config::DEFAULT_FILE)]
	config: PathBuf,
	#[arg(long)]
	listen: Option<SocketAddr>,
}
#[derive(Clone)]
struct ProxyAccess(Vec<crate::config::TrustedProxy>);

async fn proxy_access(
	State(access): State<ProxyAccess>,
	ConnectInfo(peer): ConnectInfo<SocketAddr>,
	mut request: Request,
	next: Next,
) -> Response {
	let peer = crate::config::normalize_ip(peer.ip());
	let trusted = peer.is_loopback() || access.0.iter().any(|proxy| proxy.contains(peer));
	let client = if trusted {
		request
			.headers()
			.get("x-real-ip")
			.and_then(|value| value.to_str().ok())
			.and_then(|value| value.parse::<IpAddr>().ok())
			.map(crate::config::normalize_ip)
			.unwrap_or(peer)
	} else {
		peer
	};
	let headers = request.headers_mut();
	for name in [
		"forwarded",
		"x-forwarded-for",
		"x-forwarded-host",
		"x-forwarded-proto",
	] {
		headers.remove(name);
	}
	headers.insert(
		"x-real-ip",
		HeaderValue::from_str(&client.to_string()).expect("IP address header"),
	);
	next.run(request).await
}
#[derive(Clone, Default)]
struct Runtime {
	router: Arc<RwLock<Option<Router>>>,
	ready: Arc<AtomicBool>,
	web: Arc<RwLock<crate::frontend::WebSettings>>,
	problem: Arc<RwLock<Option<&'static str>>>,
}
pub async fn run() -> Result<()> {
	tracing_subscriber::fmt()
		.with_env_filter("hoodmin=info")
		.init();
	let args = Args::parse();
	let settings = Settings::load(&args.config).unwrap_or_default();
	let listen = args.listen.unwrap_or(settings.listen);
	let access = ProxyAccess(settings.trusted_proxies.clone());
	let listener = tokio::net::TcpListener::bind(listen).await?;
	let runtime = Runtime {
		web: Arc::new(RwLock::new(settings.web)),
		..Runtime::default()
	};
	tokio::spawn(supervise(runtime.clone(), args.config));
	let router = Router::new()
		.route("/healthz", get(|| async { "ok" }))
		.route("/readyz", get(readiness))
		.route("/api/status", get(readiness))
		.fallback(dispatch)
		.with_state(runtime)
		.layer(middleware::from_fn_with_state(access, proxy_access))
		.layer(axum::middleware::from_fn(crate::web::security));
	tracing::info!(%listen,"Hoodmin HTTP hizmeti hazır");
	axum::serve(
		listener,
		router.into_make_service_with_connect_info::<SocketAddr>(),
	)
	.with_graceful_shutdown(async {
		let mut terminate =
			tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
				.expect("SIGTERM");
		tokio::select! { _=tokio::signal::ctrl_c()=>{},_=terminate.recv()=>{} }
	})
	.await?;
	Ok(())
}
async fn readiness(State(state): State<Runtime>) -> Response {
	let ready = state.ready.load(Ordering::Acquire);
	(if ready {StatusCode::OK}else{StatusCode::SERVICE_UNAVAILABLE},axum::Json(serde_json::json!({"ready":ready,"message":if ready{"Hazır"}else{state.problem.read().await.unwrap_or("Hizmet geçici olarak kullanılamıyor. Lütfen daha sonra yeniden deneyin.")}}))).into_response()
}
async fn dispatch(State(state): State<Runtime>, request: Request) -> Response {
	let path = request.uri().path();
	if crate::frontend::is_page(path) || path.starts_with("/assets/") {
		return if matches!(
			*request.method(),
			axum::http::Method::GET | axum::http::Method::HEAD
		) {
			crate::frontend::serve(
				&*state.web.read().await,
				path,
				request.method() == axum::http::Method::HEAD,
			)
			.await
		} else {
			StatusCode::METHOD_NOT_ALLOWED.into_response()
		};
	}
	// Never turn missing assets, API routes or published VPN tokens into HTML.
	if !(path == "/api"
		|| path.starts_with("/api/")
		|| path.starts_with("/s/")
		|| path.starts_with("/f/"))
	{
		return StatusCode::NOT_FOUND.into_response();
	}
	if state.ready.load(Ordering::Acquire)
		&& let Some(router) = state.router.read().await.clone()
	{
		return router
			.oneshot(request)
			.await
			.unwrap_or_else(|never| match never {});
	}
	let problem = *state.problem.read().await;
	let mut response=(StatusCode::SERVICE_UNAVAILABLE,axum::Json(serde_json::json!({"code":if problem.is_some(){"upgrade_pending"}else{"unavailable"},"error":problem.unwrap_or("Hizmet geçici olarak kullanılamıyor. Lütfen daha sonra yeniden deneyin.")}))).into_response();
	response.headers_mut().insert(
		header::CACHE_CONTROL,
		header::HeaderValue::from_static("no-store"),
	);
	response
		.headers_mut()
		.insert(header::RETRY_AFTER, header::HeaderValue::from_static("5"));
	response
}
async fn supervise(state: Runtime, path: PathBuf) {
	loop {
		let settings = match Settings::load(&path) {
			Ok(s) => s,
			Err(error) => {
				tracing::error!(detail=%crate::config::redact(&error,None),"Hoodmin yapılandırılamadı");
				tokio::time::sleep(Duration::from_secs(5)).await;
				continue;
			}
		};
		*state.web.write().await = settings.web.clone();
		let problem = crate::upgrade::problem(&settings);
		*state.problem.write().await = problem;
		if problem.is_some() {
			tokio::time::sleep(Duration::from_secs(2)).await;
			continue;
		}
		if let Err(error) = settings.validate() {
			tracing::error!(%error, "Hoodmin yapılandırması geçersiz");
			tokio::time::sleep(Duration::from_secs(5)).await;
			continue;
		}

		match initialize(&settings).await {
			Err(error) => {
				tracing::error!(detail=%crate::config::redact(&error,settings.database_url.as_deref()),"Hoodmin bağımlılıkları hazır değil")
			}
			Ok(store) => {
				let panel = match crate::web::WebState::new(
					store.clone(),
					settings.public_origin.clone(),
				) {
					Ok(p) => p,
					Err(error) => {
						tracing::error!(%error,"Panel hazırlanamadı");
						return;
					}
				};
				*state.router.write().await =
					Some(crate::agent::router(store.clone()).merge(crate::web::router(panel)));
				let notifications = tokio::spawn(crate::notifications::worker(
					store.clone(),
					settings.clone(),
				));
				let publications = tokio::spawn(crate::publication::worker(store.clone()));
				let acme = tokio::spawn(crate::acme::worker(
					store.clone(),
					settings.database_url.clone().unwrap_or_default(),
					settings.master_key_file.clone(),
				));
				loop {
					let result = match tokio::time::timeout(Duration::from_secs(3), async {
						anyhow::ensure!(
							crate::upgrade::problem(&settings).is_none(),
							"Yükseltme hazırlığı bekleniyor."
						);
						crate::config::check_schema(&store.pool).await?;
						let active: Option<String> = sqlx_core::query_scalar::query_scalar(
							"SELECT active_key_id FROM vault_state WHERE id",
						)
						.fetch_one(&store.pool)
						.await?;
						anyhow::ensure!(
							active.as_deref().is_none_or(|id| id == store.vault.id()),
							"Anahtar değişti; yeniden yükleniyor."
						);
						Ok(())
					})
					.await
					{
						Ok(result) => result,
						Err(error) => Err(error.into()),
					};
					if let Err(error) = &result {
						tracing::error!(detail=%crate::config::redact(error,settings.database_url.as_deref()),"Bağımlılık denetimi başarısız; yeniden hazırlanıyor");
						state.ready.store(false, Ordering::Release);
						break;
					}
					let ready = result.is_ok();
					let previous = state.ready.swap(ready, Ordering::AcqRel);
					if ready && !previous {
						tracing::info!("Hoodmin veritabanı bağlantısı hazır");
					}
					if let Err(error) = result
						&& previous
					{
						tracing::error!(detail=%crate::config::redact(&error,settings.database_url.as_deref()),"Veritabanı bağlantısı kullanılamıyor");
					}
					tokio::time::sleep(Duration::from_secs(5)).await;
					if Settings::load(&path)
						.ok()
						.and_then(|s| serde_json::to_value(s).ok())
						!= serde_json::to_value(&settings).ok()
					{
						break;
					}
				}
				state.ready.store(false, Ordering::Release);
				notifications.abort();
				publications.abort();
				acme.abort();
				*state.router.write().await = None;
				store.pool.close().await;
			}
		}
		tokio::time::sleep(Duration::from_secs(5)).await;
	}
}
async fn initialize(settings: &Settings) -> Result<Store> {
	let vault = settings.vault()?;
	let pool = crate::config::pool(settings.db()?).await?;
	crate::config::check_schema(&pool).await?;
	let vault = crate::rotation::bind(&pool, vault).await?;
	Ok(Store { pool, vault })
}

#[cfg(test)]
mod tests {
	use super::*;
	use axum::{
		body::{Body, to_bytes},
		http::HeaderMap,
	};

	fn app(proxies: &[&str]) -> Router {
		Router::new()
			.route(
				"/",
				get(|headers: HeaderMap| async move {
					for name in [
						"forwarded",
						"x-forwarded-for",
						"x-forwarded-host",
						"x-forwarded-proto",
					] {
						assert!(!headers.contains_key(name));
					}
					headers["x-real-ip"].to_str().unwrap().to_owned()
				}),
			)
			.layer(middleware::from_fn_with_state(
				ProxyAccess(proxies.iter().map(|value| value.parse().unwrap()).collect()),
				proxy_access,
			))
	}

	fn request(peer: &str, client: Option<&str>) -> Request {
		let mut request = Request::builder()
			.uri("/")
			.header("forwarded", "for=192.0.2.10")
			.header("x-forwarded-for", "192.0.2.10")
			.header("x-forwarded-host", "spoofed.example")
			.header("x-forwarded-proto", "https")
			.body(Body::empty())
			.unwrap();
		request
			.extensions_mut()
			.insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
		if let Some(client) = client {
			request
				.headers_mut()
				.insert("x-real-ip", client.parse().unwrap());
		}
		request
	}

	#[tokio::test]
	async fn untrusted_peer_cannot_claim_a_proxy_address() {
		let response = app(&["192.0.2.10"])
			.oneshot(request("198.51.100.20:54321", Some("192.0.2.10")))
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::OK);
		assert_eq!(
			to_bytes(response.into_body(), 128).await.unwrap(),
			"198.51.100.20"
		);
	}

	#[tokio::test]
	async fn trusted_proxy_supplies_one_valid_client_ip() {
		for peer in ["192.0.2.10:54321", "[::ffff:192.0.2.10]:54321"] {
			let response = app(&["192.0.2.10"])
				.oneshot(request(peer, Some("198.51.100.5")))
				.await
				.unwrap();
			assert_eq!(response.status(), StatusCode::OK);
			assert_eq!(
				to_bytes(response.into_body(), 128).await.unwrap(),
				"198.51.100.5"
			);
		}
	}

	#[tokio::test]
	async fn invalid_forwarded_client_falls_back_to_socket_peer() {
		for client in [None, Some("invalid"), Some("198.51.100.5, 192.0.2.10")] {
			let response = app(&["192.0.2.10"])
				.oneshot(request("192.0.2.10:54321", client))
				.await
				.unwrap();
			assert_eq!(
				to_bytes(response.into_body(), 128).await.unwrap(),
				"192.0.2.10"
			);
		}
	}

	#[tokio::test]
	async fn local_proxy_and_health_probes_keep_working() {
		for peer in ["127.0.0.1:54321", "[::1]:54321", "[::ffff:127.0.0.1]:54321"] {
			let response = app(&[])
				.oneshot(request(peer, Some("198.51.100.5")))
				.await
				.unwrap();
			assert_eq!(response.status(), StatusCode::OK);
			assert_eq!(
				to_bytes(response.into_body(), 128).await.unwrap(),
				"198.51.100.5"
			);
		}
	}

	#[tokio::test]
	async fn missing_socket_identity_fails_closed() {
		let response = app(&[]).oneshot(Request::new(Body::empty())).await.unwrap();
		assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
	}

	#[tokio::test]
	async fn cidr_trusts_headers_only_for_peers_inside_the_network() {
		for (peer, expected) in [
			("192.0.2.42:54321", "198.51.100.5"),
			("[::ffff:192.0.2.42]:54321", "198.51.100.5"),
			("192.0.3.42:54321", "192.0.3.42"),
			("[2001:db8::42]:54321", "198.51.100.5"),
			("[2001:db9::42]:54321", "2001:db9::42"),
		] {
			let response = app(&["192.0.2.0/24", "2001:db8::/64"])
				.oneshot(request(peer, Some("198.51.100.5")))
				.await
				.unwrap();
			assert_eq!(response.status(), StatusCode::OK);
			assert_eq!(to_bytes(response.into_body(), 128).await.unwrap(), expected);
		}
	}

	#[tokio::test]
	async fn empty_proxy_list_uses_the_actual_remote_ip() {
		let response = app(&[])
			.oneshot(request("198.51.100.20:54321", Some("192.0.2.10")))
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::OK);
		assert_eq!(
			to_bytes(response.into_body(), 128).await.unwrap(),
			"198.51.100.20"
		);
	}
}
