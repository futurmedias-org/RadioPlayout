//! Porte de `Security/TokenAuthenticationHandler.cs` : le schema « Bearer » des postes.

use super::principal::Principal;
use crate::http::Ctx;

/// Identite d'un jeton porteur : en-tete Authorization ou, pour un WebSocket ouvert par un navigateur, `?access_token=`. `None` : absent, invalide ou expire.
pub(crate) fn bearer(ctx: &Ctx) -> Option<Principal> {
    let token = match bearer_header(ctx) {
        Some(token) => token.to_owned(),
        None => ctx.query.joined("access_token"),
    };
    ctx.tokens.validate(&token)
}

/// Jeton d'un en-tete « Authorization: Bearer … ».
pub(crate) fn bearer_header(ctx: &Ctx) -> Option<&str> {
    let value = ctx.header("authorization")?;
    let (scheme, token) = value.split_at_checked(7)?;
    scheme.eq_ignore_ascii_case("Bearer ").then(|| token.trim())
}
