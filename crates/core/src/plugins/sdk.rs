//! Small macros for built-in plugins: `plugin!` generates `impl Builtin`, `mcp_tool!` wraps a tool match.
#[macro_export]
macro_rules! plugin {
    (
        $ty:ty, call: |$this:ident, $tool:ident, $args:ident, $session:ident| $call:block
        $(, prompt: |$p_this:ident, $p_about:ident| $prompt:block)?
        $(, worker_note: |$wn_this:ident, $wn_note:ident| $worker_note:block)?
        $(, env: |$e_this:ident, $e_session:ident| $env:block)?
        $(, wrap: |$w_this:ident, $w_session:ident, $w_argv:ident| $wrap:block)?
        $(, triggers: |$t_this:ident| $triggers:block)?
        $(, check_trigger: |$ct_this:ident, $ct_trigger:ident, $ct_target:ident| $check_trigger:block)?
        $(, watch: |$wa_this:ident, $wa_watches:ident, $wa_state:ident| $watch:block)?
        $(, start: |$s_this:ident, $s_host:ident| $start:block)?
        $(, variant: |$v_this:ident| $variant:block)?
        $(, halt: |$h_this:ident| $halt:block)?
        $(, windows: |$wi_this:ident| $windows:block)?
        $(, hook: |$hk_this:ident, $hk_target:ident, $hk_headers:ident, $hk_body:ident, $hk_ctx:ident| $hook:block)?
        $(, panel: |$pa_this:ident| $panel:block)?
        $(, panel_action: |$pact_this:ident, $pact_action:ident, $pact_id:ident, $pact_body:ident| $panel_action:block)?
        $(,)?
    ) => {
        impl $crate::plugins::Builtin for $ty {
            fn call<'a>(
                &'a self, tool: &'a str, args: &'a serde_json::Value, session: &'a dyn $crate::plugins::Session,
            ) -> $crate::plugins::Fut<'a, serde_json::Value> {
                let f = |$this: &'a Self, $tool: &'a str, $args: &'a serde_json::Value,
                         $session: &'a dyn $crate::plugins::Session| async move $call;
                Box::pin(f(self, tool, args, session))
            }
            $(
                fn prompt(&self, about: &str) -> Option<String> {
                    let f = |$p_this: &Self, $p_about: &str| $prompt; f(self, about)
                }
            )?
            $(
                fn worker_note(&self, note: &str) -> String {
                    let f = |$wn_this: &Self, $wn_note: &str| $worker_note; f(self, note)
                }
            )?
            $(
                fn env(&self, session: &str) -> Vec<(String, String)> {
                    let f = |$e_this: &Self, $e_session: &str| $env; f(self, session)
                }
            )?
            $(
                fn wrap(&self, session: &str, argv: Vec<String>) -> Vec<String> {
                    let f = |$w_this: &Self, $w_session: &str, $w_argv: Vec<String>| $wrap; f(self, session, argv)
                }
            )?
            $(
                fn triggers(&self) -> &'static [(&'static str, &'static str)] {
                    let f = |$t_this: &Self| $triggers; f(self)
                }
            )?
            $(
                fn check_trigger(&self, trigger: &str, target: &str) -> Result<(), String> {
                    let f = |$ct_this: &Self, $ct_trigger: &str, $ct_target: &str| $check_trigger;
                    f(self, trigger, target)
                }
            )?
            $(
                fn watch<'a>(
                    &'a self, watches: &'a $crate::watches::Watches, state: &'a std::path::Path,
                ) -> $crate::plugins::Fut<'a, ()> {
                    let f = |$wa_this: &'a Self, $wa_watches: &'a $crate::watches::Watches,
                             $wa_state: &'a std::path::Path| async move $watch; Box::pin(f(self, watches, state))
                }
            )?
            $(
                fn start(self: std::sync::Arc<Self>, host: std::sync::Arc<$crate::plugins::Host>) {
                    let f = |$s_this: std::sync::Arc<Self>, $s_host: std::sync::Arc<$crate::plugins::Host>| $start;
                    f(self, host)
                }
            )?
            $(
                fn variant(&self) -> Option<String> {
                    let f = |$v_this: &Self| $variant; f(self)
                }
            )?
            $(
                fn halt(&self) -> String {
                    let f = |$h_this: &Self| $halt; f(self)
                }
            )?
            $(
                fn windows(self: std::sync::Arc<Self>) -> Option<std::sync::Arc<dyn $crate::plugins::Windows>> {
                    let f = |$wi_this: std::sync::Arc<Self>| $windows; f(self)
                }
            )?
            $(
                fn hook<'a>(
                    &'a self, target: &'a str, headers: &'a http::HeaderMap, body: &'a [u8],
                    ctx: &'a $crate::plugins::HookContext<'a>,
                ) -> $crate::plugins::Fut<'a, Option<$crate::plugins::HookReply>> {
                    let f = |$hk_this: &'a Self, $hk_target: &'a str, $hk_headers: &'a http::HeaderMap,
                             $hk_body: &'a [u8], $hk_ctx: &'a $crate::plugins::HookContext<'a>| async move $hook;
                    Box::pin(f(self, target, headers, body, ctx))
                }
            )?
            $(
                fn panel(&self) -> Option<$crate::plugins::Panel> {
                    let f = |$pa_this: &Self| $panel; f(self)
                }
            )?
            $(
                fn panel_action<'a>(
                    &'a self, action: &'a str, id: &'a str, body: &'a serde_json::Value,
                ) -> $crate::plugins::Fut<'a, Result<serde_json::Value, String>> {
                    let f = |$pact_this: &'a Self, $pact_action: &'a str, $pact_id: &'a str,
                             $pact_body: &'a serde_json::Value| async move $panel_action;
                    Box::pin(f(self, action, id, body))
                }
            )?
        }
    };
}
#[macro_export]
macro_rules! mcp_tool {
    ($tool:expr, { $($pat:pat => $body:expr),* $(,)? }) => {
        $crate::plugins::args::mcp_result(match $tool {
            $($pat => $body),*
        })
    };
}
