use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use anlg_calendar::CalendarProviderType;
use desktop_runtime::{CancellationToken, Result, RuntimeHandle, ServiceError};
use futures::{
    SinkExt,
    channel::{mpsc, oneshot},
    future::BoxFuture,
};
use serde_json::json;

use crate::{
    launch::Storage,
    meeting::{
        MeetingServices,
        config::{CloudAccess, ProviderServices},
    },
    platform::permissions::NativePermissions,
    product::{
        cloud::{CloudServices, host::NativeHost},
        local::{
            HostEffects, LocalServices,
            calendar::{AccessToken, CalendarAuth, CalendarService},
            developers::DeveloperTools,
            failure,
            models::{EngineResources, ModelService},
        },
        services::{Mutation, Outcome, Panel, ProductServices, Request, Surface},
    },
};

const SANDBOX_IDENTIFIER: &str = "com.anarlog.gpui.sandbox";

pub enum HostCommand {
    Flush(oneshot::Sender<Result<()>>),
    Pause(oneshot::Sender<Result<()>>),
    Resume(oneshot::Sender<Result<()>>),
    Relaunch(oneshot::Sender<Result<()>>),
}

pub struct Effects {
    sender: mpsc::Sender<HostCommand>,
    runtime: RuntimeHandle,
    capture: Mutex<Option<Arc<dyn Fn() -> bool + Send + Sync>>>,
}

impl Effects {
    pub fn channel(runtime: RuntimeHandle) -> (Arc<Self>, mpsc::Receiver<HostCommand>) {
        let (sender, receiver) = mpsc::channel(8);
        (
            Arc::new(Self {
                sender,
                runtime,
                capture: Mutex::new(None),
            }),
            receiver,
        )
    }

    pub fn attach(&self, services: &MeetingServices) {
        *self.capture.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(services.capture.active_probe());
    }

    pub fn is_capturing(&self) -> bool {
        let Ok(capture) = self.capture.lock() else {
            // Treat a poisoned lock conservatively as active so destructive model actions stay blocked.
            return true;
        };
        capture.as_ref().is_some_and(|probe| probe())
    }

    fn idle(&self) -> Result<()> {
        drop(self.capture.lock().map_err(failure)?);
        if self.is_capturing() {
            return Err(failure("Finish the recording before changing models"));
        }
        Ok(())
    }

    fn request(
        &self,
        command: fn(oneshot::Sender<Result<()>>) -> HostCommand,
    ) -> BoxFuture<'static, Result<()>> {
        let mut sender = self.sender.clone();
        Box::pin(async move {
            let (reply, receive) = oneshot::channel();
            sender
                .send(command(reply))
                .await
                .map_err(|_| ServiceError::Closed)?;
            receive.await.map_err(|_| ServiceError::Closed)?
        })
    }
}

impl HostEffects for Effects {
    fn flush_drafts(&self) -> BoxFuture<'static, Result<()>> {
        self.request(HostCommand::Flush)
    }
    fn pause_writers(&self) -> BoxFuture<'static, Result<()>> {
        self.request(HostCommand::Pause)
    }
    fn resume_writers(&self) -> BoxFuture<'static, Result<()>> {
        self.request(HostCommand::Resume)
    }
    fn relaunch(&self) -> BoxFuture<'static, Result<()>> {
        self.request(HostCommand::Relaunch)
    }

    fn use_model(
        &self,
        model: anlg_local_model::LocalModel,
        _: String,
    ) -> BoxFuture<'static, Result<()>> {
        let idle = self.idle();
        let runtime = self.runtime.clone();
        Box::pin(async move {
            idle?;
            let (kind, provider) = match &model {
                anlg_local_model::LocalModel::Soniqo(_) => ("stt", "soniqo"),
                anlg_local_model::LocalModel::AppleSpeech(_) => ("stt", "apple_speech"),
                anlg_local_model::LocalModel::Whisper(_) => ("stt", "local_file"),
                anlg_local_model::LocalModel::GgufLlm(_) => ("llm", "local"),
                _ => ("stt", "anarlog"),
            };
            runtime.submit(move |services| async move {
                let statements = [
                    (format!("current_{kind}_provider"), provider.to_owned()),
                    (format!("current_{kind}_model"), model.cli_name().to_owned()),
                ].into_iter().map(|(key, value)| anlg_db_execute::TransactionStatement {
                    sql: "INSERT INTO app_settings (id,value_json,updated_at) VALUES (?,?,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(id) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at".into(),
                    params: vec![json!(key), json!(json!(value).to_string())], expected_rows_affected: Some(1),
                }).collect();
                services.executor.execute_transaction(statements).await.map_err(failure)?;
                Ok(())
            })?.receive().await
        })
    }
}

#[derive(Clone)]
pub struct CloudConnection {
    pub service: Option<CloudServices>,
    pub error: ServiceError,
}

impl CloudConnection {
    fn configured(&self) -> Result<CloudServices> {
        self.service.clone().ok_or_else(|| self.error.clone())
    }
}

impl ProductServices for CloudConnection {
    fn load(&self, surface: Surface, request: Request) -> BoxFuture<'static, Result<Panel>> {
        let service = self.configured();
        Box::pin(async move { service?.load(surface, request).await })
    }
    fn perform(
        &self,
        surface: Surface,
        request: Request,
        mutation: Mutation,
    ) -> BoxFuture<'static, Result<Outcome>> {
        let service = self.configured();
        Box::pin(async move { service?.perform(surface, request, mutation).await })
    }
}

impl CalendarAuth for CloudConnection {
    fn token(&self, cancel: CancellationToken) -> BoxFuture<'static, Result<AccessToken>> {
        let service = self.configured();
        Box::pin(async move { service?.token(cancel).await })
    }
    fn connect(
        &self,
        provider: CalendarProviderType,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<()>> {
        let service = self.configured();
        Box::pin(async move { service?.connect(provider, cancel).await })
    }
    fn disconnect(
        &self,
        provider: CalendarProviderType,
        connection: String,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<()>> {
        let service = self.configured();
        Box::pin(async move { service?.disconnect(provider, connection, cancel).await })
    }
}

pub struct NativeServices {
    pub local: Arc<LocalServices>,
    pub cloud: CloudConnection,
    pub providers: ProviderServices,
}

impl NativeServices {
    pub async fn new(
        runtime: RuntimeHandle,
        storage: Storage,
        effects: Arc<Effects>,
        _host: Arc<NativeHost>,
    ) -> Result<Self> {
        let api = std::env::var("VITE_API_URL").unwrap_or_else(|_| "https://api.anarlog.so".into());
        anlg_host::set_first_party_api(&api);
        let shipping_store = storage.shipping_store();
        let profile = storage.root;
        let identifier = storage
            .channel
            .map_or(SANDBOX_IDENTIFIER, |channel| channel.identifier());
        // Local libraries never restore an account or start replication/attachment backup.
        let cloud = CloudConnection {
            service: None,
            error: failure(
                "Online accounts and cloud storage are unavailable in this local edition",
            ),
        };
        let resources = crate::platform::package::Resources::current();
        let executable = |name| {
            resources
                .as_ref()
                .map(|resources| resources.executable(name))
                .unwrap_or_default()
        };
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .ok_or_else(|| failure("No home directory configured"))?;
        let capture_effects = Arc::downgrade(&effects);
        let languages_runtime = runtime.clone();
        let models = Arc::new(
            ModelService::new(
                profile.join("models"),
                EngineResources {
                    argmax: executable("argmax"),
                    llama_server: executable("llama-server"),
                    argmax_api_key: std::env::var("ARGMAX_API_KEY").unwrap_or_default(),
                },
            )
            .with_capture_active(Arc::new(move || {
                capture_effects
                    .upgrade()
                    .is_some_and(|effects| effects.is_capturing())
            }))
            .with_meeting_languages(Arc::new(move || {
                let runtime = languages_runtime.clone();
                Box::pin(async move {
                    crate::meeting::config::preferences(&runtime)
                        .await?
                        .languages()
                })
            })),
        );
        let model_runtime = runtime.clone();
        let model_service = models.clone();
        let on_device_runtime = runtime.clone();
        let on_device_models = models.clone();
        let provider_cloud = cloud.clone();
        let providers = ProviderServices {
            runtime: runtime.clone(),
            api_url: api.clone(),
            cloud: Arc::new(move || {
                let cloud = provider_cloud.configured();
                Box::pin(async move { cloud?.provider_access().await })
                    as BoxFuture<'static, Result<CloudAccess>>
            }),
            local: Arc::new(move |request| {
                let models = model_service.clone();
                let runtime = model_runtime.clone();
                Box::pin(async move {
                    runtime
                        .service(move |services| async move {
                            if let Some(path) = request.file {
                                return models.start_file(&path).await;
                            }
                            let model = ModelService::resolve(&request.model)?;
                            let cancel = services.shutdown_requested.clone();
                            if request.batch {
                                models.batch(model, cancel).await
                            } else {
                                models.start(model, cancel).await
                            }
                        })?
                        .receive()
                        .await
                })
            }),
            on_device: Arc::new(move || {
                let runtime = on_device_runtime.clone();
                let models = on_device_models.clone();
                Box::pin(async move {
                    let result = async {
                        runtime
                            .service(move |_| async move {
                                let soniqo_available =
                                    anlg_local_model::SoniqoModel::ParakeetStreaming
                                        .is_available_on_current_platform();
                                let apple_speech_available = tokio::task::spawn_blocking(|| {
                                    anlg_transcribe_speechanalyzer::AppleSpeechModel::Default
                                        .is_available_on_current_platform()
                                })
                                .await
                                .unwrap_or(false);
                                let mut installed_stt_models = std::collections::BTreeSet::new();
                                for model in ModelService::registry() {
                                    if matches!(
                                        model,
                                        anlg_local_model::LocalModel::Soniqo(_)
                                            | anlg_local_model::LocalModel::AppleSpeech(_)
                                            | anlg_local_model::LocalModel::Whisper(_)
                                    ) && models
                                        .state(model.clone())
                                        .await
                                        .is_ok_and(|state| state.installed)
                                    {
                                        installed_stt_models.insert(model.cli_name().to_owned());
                                    }
                                }
                                let apple_foundation_unavailable =
                                    match crate::meeting::foundation::availability().await {
                                        crate::meeting::foundation::Availability::Available => None,
                                        crate::meeting::foundation::Availability::Unavailable(
                                            reason,
                                        ) => Some(reason),
                                    };
                                Ok(crate::meeting::config::OnDeviceStatus {
                                    soniqo_available,
                                    apple_speech_available,
                                    installed_stt_models,
                                    apple_foundation_unavailable,
                                })
                            })?
                            .receive()
                            .await
                    }
                    .await;
                    result.unwrap_or_default()
                })
            }),
            secret: crate::meeting::config::keyring_secrets(identifier.into()),
            secret_write: crate::meeting::subscription::keyring_writer(identifier.into()),
            subscription_coordinator: Default::default(),
        };
        let stop_models = models.clone();
        runtime
            .register_shutdown(
                desktop_runtime::ShutdownPhase::StopServices,
                Box::new(move || Box::pin(async move { stop_models.stop().await })),
            )?
            .receive()
            .await?;
        let local = Arc::new(LocalServices {
            runtime,
            cloud: Arc::new(cloud.clone()),
            host: effects,
            permissions: NativePermissions::new(Arc::new(anlg_audio_actual::ActualAudio)),
            models,
            calendar: CalendarService::new(api.into(), Arc::new(cloud.clone())),
            developers: DeveloperTools {
                // Shipping's `externalBin` sidecar, beside the app's executable.
                bundled_cli: executable("anarlog-cli"),
                home,
                command_name: crate::platform::package::channel()
                    .map_or("anarlog", anlg_desktop_identity::Channel::executable),
                version: crate::platform::package::VERSION,
            },
            storage_root: profile,
            database_dir: storage.database_dir.clone(),
            storage_pointer: storage.pointer,
            shipping_store,
        });
        Ok(Self {
            local,
            cloud,
            providers,
        })
    }
}
