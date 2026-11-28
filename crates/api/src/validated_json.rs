use axum::{
    Json,
    extract::{FromRequest, OptionalFromRequest, Request},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use garde::Validate;
use serde::de::DeserializeOwned;

/// Axum JSON extractor that deserializes `T` and validates it with [`garde::Validate`], returning
/// `400 Bad Request` with the validation report before the route handler runs.
pub(crate) struct ValidatedJson<T>(pub(crate) T);

impl<S, T> FromRequest<S> for ValidatedJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate<Context = ()>,
{
    type Rejection = Response;

    /// Deserializes a JSON request body into `T` and validates all `garde` constraints.
    ///
    /// # Errors
    /// Returns Axum's JSON rejection response on malformed JSON, or `400 Bad Request` when `garde`
    /// validation fails.
    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        // Parse the JSON body first so syntax errors return Axum's JSON rejection.
        let Json(value) = <Json<T> as FromRequest<S>>::from_request(req, state)
            .await
            .map_err(IntoResponse::into_response)?;
        // Enforce all declarative garde constraints before handing the payload to the route.
        value
            .validate()
            .map_err(|report| (StatusCode::BAD_REQUEST, report.to_string()).into_response())?;
        Ok(Self(value))
    }
}

impl<S, T> OptionalFromRequest<S> for ValidatedJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate<Context = ()>,
{
    type Rejection = Response;

    /// Deserializes an optional JSON request body into `Some(ValidatedJson(T))`, returning
    /// `Ok(None)` when no JSON body is present and validating `T` with `garde` when present.
    ///
    /// # Errors
    /// Returns Axum's JSON rejection response on malformed JSON, or `400 Bad Request` when `garde`
    /// validation fails.
    async fn from_request(req: Request, state: &S) -> Result<Option<Self>, Self::Rejection> {
        // Allow absent request bodies to pass through as None.
        let Some(Json(value)) = <Json<T> as OptionalFromRequest<S>>::from_request(req, state)
            .await
            .map_err(IntoResponse::into_response)?
        else {
            return Ok(None);
        };
        // Validate the payload with garde whenever a body was provided.
        value
            .validate()
            .map_err(|report| (StatusCode::BAD_REQUEST, report.to_string()).into_response())?;
        Ok(Some(Self(value)))
    }
}
