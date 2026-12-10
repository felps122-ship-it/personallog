//! Local CLI, MCP and agent skill tools.

use std::time::Duration;

use desktop_runtime::{Result, RuntimeHandle};
use futures::future::BoxFuture;
use gpui::{
    Animation, AnimationExt, AnyElement, ClipboardItem, Context, Div, ElementId, EventEmitter,
    Global, Render, SharedString, Stateful, Subscription, Transformation, Window, div, img,
    percentage, prelude::*, px, rgb, svg,
};

use super::{
    developers::{CliState, CliStatus, DeveloperTools, SkillAgent, SkillAgentStatus},
    failure,
};
use crate::i18n;
use crate::ui::a11y::Accessible;
use crate::{
    application::toasts,
    product::{PlanRequired, controls},
    ui::theme::{MEDIUM, Theme, radius, theme},
};

const GUIDE_URL: &str = "https://docs.anarlog.so/agents/overview";

/// The page's local services, installed once the native services start.
#[derive(Clone)]
pub struct Developers {
    pub runtime: RuntimeHandle,
    pub tools: DeveloperTools,
}

impl Global for Developers {}

impl Developers {
    fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(DeveloperTools) -> std::result::Result<T, String> + Send + 'static,
    ) -> BoxFuture<'static, Result<T>> {
        let (runtime, tools) = (self.runtime.clone(), self.tools.clone());
        Box::pin(async move {
            runtime
                .service(move |_| async move {
                    tokio::task::spawn_blocking(move || work(tools))
                        .await
                        .map_err(failure)?
                        .map_err(failure)
                })?
                .receive()
                .await
        })
    }
}

enum Load<T> {
    Pending,
    Ready(T),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Variant {
    Primary,
    Outline,
}

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Success,
    Error,
}

pub struct DevelopersView {
    cli: Load<CliStatus>,
    installing: bool,
    agents: Vec<SkillAgentStatus>,
    skill_menu: bool,
    adding_skill: bool,
    loaded_local: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PlanRequired> for DevelopersView {}

impl DevelopersView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe_global::<Developers>(|this, cx| this.load_local(cx))];
        let mut view = Self {
            cli: Load::Pending,
            installing: false,
            agents: Vec::new(),
            skill_menu: false,
            adding_skill: false,
            loaded_local: false,
            _subscriptions: subscriptions,
        };
        view.load_local(cx);
        view
    }

    fn run<T: 'static>(
        &mut self,
        work: BoxFuture<'static, Result<T>>,
        done: impl FnOnce(&mut Self, Result<T>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                done(this, result, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Shipping's `toast.success` / `toast.error`.
    fn toast(&mut self, tone: Tone, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        match tone {
            Tone::Success => toasts::success(message, cx),
            Tone::Error => toasts::error(message, cx),
        }
    }

    fn toast_resolved(
        &mut self,
        tone: Tone,
        text: impl Into<SharedString>,
        locale: &'static str,
        cx: &mut Context<Self>,
    ) {
        let toast = match tone {
            Tone::Success => toasts::Toast::success(text),
            Tone::Error => toasts::Toast::error(text),
        };
        toasts::show(toast.locale(locale), cx);
    }

    fn copy(&mut self, text: String, message: &'static str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let resolved = i18n::t_resolved(message, cx);
        self.toast_resolved(Tone::Success, resolved.text, resolved.locale, cx);
    }

    fn load_local(&mut self, cx: &mut Context<Self>) {
        let Some(developers) = cx.try_global::<Developers>().cloned() else {
            return;
        };
        if std::mem::replace(&mut self.loaded_local, true) {
            return;
        }
        self.run(
            developers.blocking(|tools| Ok(tools.cli_status())),
            |this, result, _| {
                this.cli = match result {
                    Ok(status) => Load::Ready(status),
                    Err(error) => Load::Failed(error.to_string()),
                }
            },
            cx,
        );
        self.load_agents(cx);
    }

    fn load_agents(&mut self, cx: &mut Context<Self>) {
        let Some(developers) = cx.try_global::<Developers>().cloned() else {
            return;
        };
        self.run(
            developers.blocking(|tools| Ok(tools.skill_agents())),
            |this, result, _| {
                if let Ok(agents) = result {
                    this.agents = agents;
                }
            },
            cx,
        );
    }

    fn install_cli(&mut self, cx: &mut Context<Self>) {
        let Some(developers) = cx.try_global::<Developers>().cloned() else {
            return;
        };
        self.installing = true;
        self.run(
            developers.blocking(|tools| tools.install_cli()),
            |this, result, cx| {
                this.installing = false;
                match result {
                    Ok(status) => {
                        if status.state == CliState::Installed {
                            let (message, locale) = i18n::tf_resolved(
                                "{0} is ready to use",
                                &[("0", status.command_name.as_str())],
                                cx,
                            );
                            this.toast_resolved(Tone::Success, message, locale, cx);
                        } else if let Some(details) = status.details.clone() {
                            this.toast(Tone::Error, details, cx);
                        } else {
                            let (message, locale) = i18n::tf_resolved(
                                "{0} could not be installed",
                                &[("0", status.command_name.as_str())],
                                cx,
                            );
                            this.toast_resolved(Tone::Error, message, locale, cx);
                        }
                        this.cli = Load::Ready(status);
                    }
                    Err(error) => this.toast(Tone::Error, error.to_string(), cx),
                }
            },
            cx,
        );
    }

    fn replace_cli_keeping_backup(&mut self, cx: &mut Context<Self>) {
        let Some(developers) = cx.try_global::<Developers>().cloned() else {
            return;
        };
        self.installing = true;
        self.run(
            developers.blocking(|tools| tools.replace_cli_keeping_backup()),
            |this, result, cx| {
                this.installing = false;
                match result {
                    Ok(outcome) => {
                        let status = outcome.status;
                        if status.state == CliState::Installed {
                            match outcome.backup_path {
                                Some(backup) => this.toast(
                                    Tone::Success,
                                    format!(
                                        "{} replaced; previous file kept at {}",
                                        status.command_name,
                                        backup.display()
                                    ),
                                    cx,
                                ),
                                None => {
                                    let (message, locale) = i18n::tf_resolved(
                                        "{0} is ready to use",
                                        &[("0", status.command_name.as_str())],
                                        cx,
                                    );
                                    this.toast_resolved(Tone::Success, message, locale, cx);
                                }
                            }
                        } else {
                            let base = status.details.clone().unwrap_or_else(|| {
                                i18n::tf(
                                    "{0} could not be installed",
                                    &[("0", status.command_name.as_str())],
                                    cx,
                                )
                                .to_string()
                            });
                            let message = match outcome.backup_path {
                                Some(backup) => {
                                    format!("{base} Previous file kept at {}.", backup.display())
                                }
                                None => base,
                            };
                            this.toast(Tone::Error, message, cx);
                        }
                        this.cli = Load::Ready(status);
                    }
                    Err(error) => this.toast(Tone::Error, error.to_string(), cx),
                }
            },
            cx,
        );
    }

    fn add_skill(&mut self, agents: Vec<SkillAgent>, cx: &mut Context<Self>) {
        let Some(developers) = cx.try_global::<Developers>().cloned() else {
            return;
        };
        self.skill_menu = false;
        self.adding_skill = true;
        self.run(
            developers.blocking(move |tools| {
                agents
                    .into_iter()
                    .map(|agent| tools.install_skill(agent))
                    .collect::<std::result::Result<Vec<_>, _>>()
            }),
            |this, result, cx| {
                this.adding_skill = false;
                match result {
                    Ok(added) => {
                        let (message, locale) = match added.as_slice() {
                            [one] => i18n::tf_resolved(
                                "Anarlog skill added to {0}",
                                &[("0", one.agent.display_name())],
                                cx,
                            ),
                            many => i18n::tf_resolved(
                                "Anarlog skill added to {0} agents",
                                &[("0", &many.len().to_string())],
                                cx,
                            ),
                        };
                        this.toast_resolved(Tone::Success, message, locale, cx);
                    }
                    Err(error) => this.toast(Tone::Error, error.to_string(), cx),
                }
                this.load_agents(cx);
            },
            cx,
        );
    }
}

fn button(
    id: impl Into<ElementId>,
    variant: Variant,
    enabled: bool,
    colors: &Theme,
) -> Stateful<Div> {
    let (primary, accent) = (colors.primary, colors.accent);
    div()
        .id(id)
        .h(px(28.))
        .px_3()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap_2()
        .rounded(radius::FULL)
        .text_xs()
        .line_height(px(16.))
        .font_weight(MEDIUM)
        .whitespace_nowrap()
        .map(|button| match variant {
            Variant::Primary => button
                .bg(primary)
                .text_color(colors.primary_foreground)
                .shadow_xs()
                .when(enabled, |button| {
                    button.hover(move |style| style.bg(primary.opacity(0.9)))
                }),
            Variant::Outline => button
                .border_1()
                .border_color(colors.input)
                .bg(colors.background)
                .shadow_xs()
                .when(enabled, |button| {
                    button.hover(move |style| style.bg(accent))
                }),
        })
        .when(!enabled, |button| button.opacity(0.5))
        .when(enabled, |button| button.cursor_pointer())
}

fn spinner(id: &'static str, size: f32, color: gpui::Hsla) -> AnyElement {
    controls::icon("product/LoaderCircleIcon.svg", size, color)
        .with_animation(
            id,
            Animation::new(Duration::from_secs(1)).repeat(),
            |icon, delta| icon.with_transformation(Transformation::rotate(percentage(delta))),
        )
        .into_any_element()
}

fn small(colors: &Theme) -> Div {
    div()
        .text_xs()
        .line_height(px(16.))
        .text_color(colors.muted_foreground)
}

fn label(text: impl Into<SharedString>) -> Div {
    div()
        .text_sm()
        .line_height(px(20.))
        .font_weight(MEDIUM)
        .child(text.into())
}

/// A row with a title (and detail) on the left and its control on the right.
fn row(left: impl IntoElement, right: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(div().min_w_0().child(left))
        .child(div().flex().flex_shrink_0().gap_2().child(right))
}

fn agent_icon(agent: SkillAgent, dark: bool, colors: &Theme) -> AnyElement {
    let image = |path: &'static str| img(path).size(px(16.)).flex_shrink_0().into_any_element();
    let tinted = |path: &'static str| {
        svg()
            .path(path)
            .size(px(16.))
            .flex_shrink_0()
            .text_color(colors.popover_foreground)
            .into_any_element()
    };
    match agent {
        SkillAgent::ClaudeCode => image("product/providers/claude.svg"),
        SkillAgent::Codex => tinted("product/providers/openai.svg"),
        SkillAgent::Cursor => tinted("product/providers/cursor.svg"),
        SkillAgent::Opencode if dark => image("product/OpenCodeDark.svg"),
        SkillAgent::Opencode => image("product/OpenCodeLight.svg"),
    }
}

impl DevelopersView {
    fn cli_section(&mut self, colors: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let status = match &self.cli {
            Load::Ready(status) => Some(status.clone()),
            _ => None,
        };
        let installed = status
            .as_ref()
            .is_some_and(|status| status.state == CliState::Installed);
        let mcp_ready = status.as_ref().is_some_and(CliStatus::managed_binary_ready);
        let replace_with_backup = status.as_ref().is_some_and(|status| {
            status.state == CliState::Conflict && status.can_replace_with_backup
        });
        let can_install = status.as_ref().is_some_and(|status| {
            status.supported
                && status.state != CliState::ResourceMissing
                && (status.state != CliState::Conflict || status.can_replace_with_backup)
        });
        let detail = match &self.cli {
            Load::Pending => Some(
                div()
                    .mt_1()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_xs()
                    .line_height(px(16.))
                    .text_color(colors.muted_foreground)
                    .child(spinner("cli-checking", 12., colors.muted_foreground))
                    .child(i18n::t("Checking…", cx)),
            ),
            Load::Failed(error) => Some(
                div()
                    .mt_1()
                    .text_xs()
                    .line_height(px(16.))
                    .text_color(colors.destructive)
                    .child(i18n::tf(
                        "Could not check the CLI: {0}",
                        &[("0", error)],
                        cx,
                    )),
            ),
            Load::Ready(status) if status.state == CliState::Installed => None,
            Load::Ready(status) => {
                let text = if matches!(
                    status.state,
                    CliState::Shadowed
                        | CliState::Conflict
                        | CliState::Unsupported
                        | CliState::ResourceMissing
                ) {
                    status
                        .details
                        .clone()
                        .map(SharedString::from)
                        .unwrap_or_else(|| i18n::t_shared("Unavailable", cx))
                } else {
                    i18n::t_shared("Not installed", cx)
                };
                let dot = if matches!(status.state, CliState::Conflict | CliState::Shadowed) {
                    rgb(0xf59e0b).into()
                } else {
                    colors.muted_foreground.opacity(0.5)
                };
                Some(
                    div()
                        .mt_1()
                        .flex()
                        .items_start()
                        .gap(px(6.))
                        .text_xs()
                        .line_height(px(16.))
                        .child(
                            div()
                                .mt_1()
                                .size(px(8.))
                                .flex_shrink_0()
                                .rounded(radius::FULL)
                                .bg(dot),
                        )
                        .child(div().text_color(colors.muted_foreground).child(text)),
                )
            }
        };
        let check: gpui::Hsla = if colors.background.l < 0.5 {
            rgb(0x34d399).into()
        } else {
            rgb(0x059669).into()
        };
        let cli = row(
            div()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(label(i18n::t("Anarlog CLI", cx)))
                        .when(installed, |view| {
                            view.child(controls::icon(
                                "product/CheckmarkCircle02Icon.svg",
                                14.,
                                check,
                            ))
                        }),
                )
                .children(detail),
            button(
                "install-cli",
                Variant::Primary,
                can_install && !self.installing,
                colors,
            )
            .map(|button| {
                if self.installing {
                    button.child(spinner("cli-installing", 14., colors.primary_foreground))
                } else if replace_with_backup {
                    button.child(i18n::t("Replace (keep backup)", cx))
                } else if mcp_ready {
                    button.child(i18n::t("Reinstall", cx))
                } else {
                    button.child(i18n::t("Install", cx))
                }
            })
            .when(can_install && !self.installing, |button| {
                button.on_click(cx.listener(move |this, _, _, cx| {
                    if replace_with_backup {
                        this.replace_cli_keeping_backup(cx);
                    } else {
                        this.install_cli(cx);
                    }
                }))
            }),
        );
        let configuration = super::developers::mcp_configuration(
            status
                .as_ref()
                .map(|status| {
                    if mcp_ready {
                        status.install_path.as_str()
                    } else {
                        status.command_name.as_str()
                    }
                })
                .unwrap_or("anarlog"),
        );
        let copy_config = i18n::t_resolved("Copy config", cx);
        let mcp = row(
            label(i18n::t("MCP server", cx)),
            button("copy-mcp", Variant::Outline, mcp_ready, colors)
                .a11y_button(copy_config.text)
                .a11y_language(copy_config.locale)
                .child(controls::icon(
                    "product/CopyIcon.svg",
                    14.,
                    colors.foreground,
                ))
                .child(copy_config.text)
                .when(mcp_ready, |button| {
                    button.on_click(cx.listener(move |this, _, _, cx| {
                        this.copy(configuration.clone(), "MCP configuration copied", cx)
                    }))
                }),
        );
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(controls::section_title(i18n::t("CLI & MCP", cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(cli)
                    .child(mcp)
                    .child(self.skills_row(colors, window, cx)),
            )
    }

    fn skills_row(&mut self, colors: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let enabled = !self.agents.is_empty() && !self.adding_skill;
        let add_skill_to = i18n::t_resolved("Add skill to…", cx);
        let trigger = button("add-skill", Variant::Outline, enabled, colors)
            .a11y_button(add_skill_to.text)
            .a11y_language(add_skill_to.locale)
            .map(|button| {
                if self.adding_skill {
                    button.child(spinner("skill-installing", 14., colors.foreground))
                } else {
                    button.child(add_skill_to.text).child(controls::icon(
                        "product/ArrowDown01Icon.svg",
                        14.,
                        colors.foreground,
                    ))
                }
            })
            .when(enabled, |button| {
                button.on_click(cx.listener(|this, _, _, cx| {
                    this.skill_menu = !this.skill_menu;
                    cx.notify();
                }))
            });
        row(
            div()
                .child(label(i18n::t("Agent skills", cx)))
                .child(small(colors).mt_1().child(i18n::t(
                    "Teach coding agents when and how to use the Anarlog CLI and MCP",
                    cx,
                ))),
            div().relative().child(trigger).child(controls::dropdown(
                "add-skill-menu",
                self.skill_menu.then(|| self.skill_menu(colors, cx)),
                true,
                |this: &mut Self| this.skill_menu = false,
                window,
                cx,
            )),
        )
    }

    fn skill_menu(&self, colors: &Theme, cx: &mut Context<Self>) -> Div {
        let dark = colors.background.l < 0.5;
        let detected = self
            .agents
            .iter()
            .filter(|agent| agent.detected)
            .map(|agent| agent.agent)
            .collect::<Vec<_>>();
        let accent = colors.accent;
        let item = |id: ElementId, enabled: bool| {
            div()
                .id(id)
                .px_3()
                .py(px(6.))
                .flex()
                .items_center()
                .gap_2()
                .rounded(radius::FULL)
                .text_sm()
                .line_height(px(20.))
                .when(!enabled, |item| item.opacity(0.5))
                .when(enabled, |item| item.hover(move |style| style.bg(accent)))
        };
        let all_enabled = !detected.is_empty();
        div()
            .mt_1()
            .w(px(208.))
            .p(px(2.))
            .rounded(radius::XL)
            .border_1()
            .border_color(colors.app_floating_border)
            .bg(colors.app_floating_chrome)
            .text_color(colors.popover_foreground)
            .shadow_lg()
            .occlude()
            .child(
                div()
                    .p(px(6.))
                    .rounded(radius::LG)
                    .border_1()
                    .border_color(colors.app_floating_border)
                    .bg(colors.app_floating_panel)
                    .flex()
                    .flex_col()
                    .child(
                        item("skill-all".into(), all_enabled)
                            .child(i18n::t("Install to all agents", cx))
                            .when(all_enabled, |item| {
                                item.on_click(cx.listener(move |this, _, _, cx| {
                                    this.add_skill(detected.clone(), cx)
                                }))
                            }),
                    )
                    .child(div().mx(px(-4.)).my_1().h(px(1.)).bg(colors.muted))
                    .children(self.agents.iter().map(|status| {
                        let agent = status.agent;
                        item(
                            SharedString::from(format!("skill-{agent:?}")).into(),
                            status.detected,
                        )
                        .child(agent_icon(agent, dark, colors))
                        .child(div().flex_1().child(agent.display_name()))
                        .when(status.installed, |item| {
                            item.child(controls::icon(
                                "product/CheckIcon.svg",
                                14.,
                                colors.popover_foreground,
                            ))
                        })
                        .when(status.detected, |item| {
                            item.on_click(
                                cx.listener(move |this, _, _, cx| this.add_skill(vec![agent], cx)),
                            )
                        })
                    })),
            )
    }
}

impl Render for DevelopersView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme(window);
        let guide = i18n::t_resolved("Guide", cx);
        div()
            .flex()
            .flex_col()
            .gap_8()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(controls::page_title(i18n::t("Developers", cx)))
                    .child(
                        button("developers-guide", Variant::Outline, true, &colors)
                            .a11y_button(guide.text)
                            .a11y_language(guide.locale)
                            .child(guide.text)
                            .child(controls::icon(
                                "product/ExternalLinkIcon.svg",
                                14.,
                                colors.foreground,
                            ))
                            .on_click(|_, _, cx| cx.open_url(GUIDE_URL)),
                    ),
            )
            .child(self.cli_section(&colors, window, cx))
    }
}
