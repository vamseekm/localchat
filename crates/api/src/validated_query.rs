use axum::{
    extract::{FromRequestParts, Query},
    http::{StatusCode, request::Parts},
    response::{IntoResponse, Response},
};
use garde::Validate;
use serde::de::DeserializeOwned;

/// Boxed HTTP rejection returned when query-string decoding or `garde` validation fails.
pub(crate) struct ValidatedQueryRejection(Box<Response>);

impl ValidatedQueryRejection {
    /// Boxes an HTTP rejection response to keep extractor error sizes compact.
    fn from_response(response: Response) -> Self {
        Self(Box::new(response))
    }
}

impl IntoResponse for ValidatedQueryRejection {
    /// Unboxes and returns the inner HTTP rejection [`Response`].
    fn into_response(self) -> Response {
        *self.0
    }
}

/// Axum query extractor that deserializes `T` from the URL query string and validates it with
/// [`garde::Validate`], returning `400 Bad Request` with the validation report before the route
/// handler runs.
pub(crate) struct ValidatedQuery<T>(pub(crate) T);

impl<S, T> FromRequestParts<S> for ValidatedQuery<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate<Context = ()>,
{
    type Rejection = ValidatedQueryRejection;

    /// Deserializes query parameters into `T` and validates all `garde` constraints.
    ///
    /// # Errors
    /// Returns Axum's query rejection response (`400 Bad Request`) on malformed or missing query
    /// parameters, or `400 Bad Request` when `garde` validation fails.
    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let Query(value) = <Query<T> as FromRequestParts<S>>::from_request_parts(parts, state)
            .await
            .map_err(|err| ValidatedQueryRejection::from_response(err.into_response()))?;
        value.validate().map_err(|report| {
            ValidatedQueryRejection::from_response(
                (StatusCode::BAD_REQUEST, report.to_string()).into_response(),
            )
        })?;
        Ok(Self(value))
    }
}
