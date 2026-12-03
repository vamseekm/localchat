use axum::{
    Json,
    extract::{FromRequest, OptionalFromRequest, Request},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use garde::Validate;
use serde::de::DeserializeOwned;

/// Boxed HTTP rejection returned when JSON decoding or `garde` validation fails.
pub(crate) struct ValidatedJsonRejection(Box<Response>);

impl ValidatedJsonRejection {
    fn from_response(response: Response) -> Self {
        Self(Box::new(response))
    }
}

impl IntoResponse for ValidatedJsonRejection {
    fn into_response(self) -> Response {
        *self.0
    }
}

/// Axum JSON extractor that deserializes `T` and validates it with [`garde::Validate`], returning
/// `400 Bad Request` with the validation report before the route handler runs.
pub(crate) struct ValidatedJson<T>(pub(crate) T);

impl<T: Validate<Context = ()>> ValidatedJson<T> {
    /// Enforces all declarative `garde` rules on `value` or returns `400 Bad Request`.
    fn from_value(value: T) -> Result<Self, ValidatedJsonRejection> {
        value.validate().map_err(|report| {
            ValidatedJsonRejection::from_response(
                (StatusCode::BAD_REQUEST, report.to_string()).into_response(),
            )
        })?;
        Ok(Self(value))
    }
}

impl<S, T> FromRequest<S> for ValidatedJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate<Context = ()>,
{
    type Rejection = ValidatedJsonRejection;

    /// Deserializes a JSON request body into `T` and validates all `garde` constraints.
    ///
    /// # Errors
    /// Returns Axum's JSON rejection response on malformed JSON, or `400 Bad Request` when `garde`
    /// validation fails.
    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(value) = <Json<T> as FromRequest<S>>::from_request(req, state)
            .await
            .map_err(|err| ValidatedJsonRejection::from_response(err.into_response()))?;
        Self::from_value(value)
    }
}

impl<S, T> OptionalFromRequest<S> for ValidatedJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate<Context = ()>,
{
    type Rejection = ValidatedJsonRejection;

    /// Deserializes an optional JSON request body into `Some(ValidatedJson(T))`, returning
    /// `Ok(None)` when no JSON body is present and validating `T` with `garde` when present.
    ///
    /// # Errors
    /// Returns Axum's JSON rejection response on malformed JSON, or `400 Bad Request` when `garde`
    /// validation fails.
    async fn from_request(req: Request, state: &S) -> Result<Option<Self>, Self::Rejection> {
        let maybe = <Json<T> as OptionalFromRequest<S>>::from_request(req, state)
            .await
            .map_err(|err| ValidatedJsonRejection::from_response(err.into_response()))?;
        maybe.map(|Json(value)| Self::from_value(value)).transpose()
    }
}
