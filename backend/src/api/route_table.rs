//! Route registration that cannot skip the access policy.
//!
//! [`RouteTable`] is the only way routes are added to the application. Each call names a
//! method, a path, a [`Policy`] and a handler; leaving the policy out does not compile.
//! The table attaches the matching middleware itself and records what it registered, so
//! tests can compare the declared policies with the router axum really serves
//! (`tests/integration/api/test_route_policies.rs`).

use axum::{
    Router,
    handler::Handler,
    middleware,
    routing::{MethodFilter, on},
};
use http::Method;

use crate::{
    AppState,
    auth::policy::Policy,
    middleware::{
        auth::require_auth, external_writes::confirm_external_writes, policy::enforce_policy,
    },
};

/// One registered route: what it answers to and who may call it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteEntry {
    pub method: Method,
    /// Full path, including any prefix, with `:param` placeholders.
    pub path: String,
    pub policy: Policy,
}

/// Collects routes together with their policies, then builds the router.
#[derive(Default)]
pub struct RouteTable {
    prefix: &'static str,
    /// [`Policy::Public`] routes. No authentication middleware.
    public: Router<AppState>,
    /// Everything else. Wrapped in `require_auth` when the router is built.
    protected: Router<AppState>,
    entries: Vec<RouteEntry>,
}

impl RouteTable {
    /// A table whose routes all live under `prefix` (`""` for none).
    pub fn new(prefix: &'static str) -> Self {
        Self {
            prefix,
            ..Self::default()
        }
    }

    pub fn get<H, T>(self, path: &str, policy: Policy, handler: H) -> Self
    where
        H: Handler<T, AppState>,
        T: 'static,
    {
        self.add(Method::GET, MethodFilter::GET, path, policy, handler)
    }

    pub fn post<H, T>(self, path: &str, policy: Policy, handler: H) -> Self
    where
        H: Handler<T, AppState>,
        T: 'static,
    {
        self.add(Method::POST, MethodFilter::POST, path, policy, handler)
    }

    pub fn put<H, T>(self, path: &str, policy: Policy, handler: H) -> Self
    where
        H: Handler<T, AppState>,
        T: 'static,
    {
        self.add(Method::PUT, MethodFilter::PUT, path, policy, handler)
    }

    pub fn patch<H, T>(self, path: &str, policy: Policy, handler: H) -> Self
    where
        H: Handler<T, AppState>,
        T: 'static,
    {
        self.add(Method::PATCH, MethodFilter::PATCH, path, policy, handler)
    }

    pub fn delete<H, T>(self, path: &str, policy: Policy, handler: H) -> Self
    where
        H: Handler<T, AppState>,
        T: 'static,
    {
        self.add(Method::DELETE, MethodFilter::DELETE, path, policy, handler)
    }

    fn add<H, T>(
        mut self,
        method: Method,
        filter: MethodFilter,
        path: &str,
        policy: Policy,
        handler: H,
    ) -> Self
    where
        H: Handler<T, AppState>,
        T: 'static,
    {
        let route = on(filter, handler);
        if policy == Policy::Public {
            self.public = self.public.route(path, route);
        } else {
            // `route_layer`: a method the path does not serve stays a 405.
            let route = route.route_layer(middleware::from_fn(move |auth, req, next| {
                enforce_policy(policy, auth, req, next)
            }));
            self.protected = self.protected.route(path, route);
        }
        self.entries.push(RouteEntry {
            method,
            path: format!("{}{}", self.prefix, path),
            policy,
        });
        self
    }

    /// Every registered route with its policy, in registration order.
    pub fn entries(&self) -> &[RouteEntry] {
        &self.entries
    }

    /// Build the router: the confirmation of external writes around the protected routes,
    /// authentication around both, then the prefix.
    pub fn into_router(self, state: AppState) -> Router {
        let routes = if self.entries.iter().any(|e| e.policy != Policy::Public) {
            let protected = self
                .protected
                .layer(middleware::from_fn_with_state(
                    state.clone(),
                    confirm_external_writes,
                ))
                .layer(middleware::from_fn_with_state(
                    state.db.clone(),
                    require_auth,
                ));
            self.public.merge(protected)
        } else {
            self.public
        };
        let routes = if self.prefix.is_empty() {
            routes
        } else {
            Router::new().nest(self.prefix, routes)
        };
        routes.with_state(state)
    }
}
