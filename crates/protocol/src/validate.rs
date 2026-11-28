use crate::storage::{TEMPERATURE_MAX, TEMPERATURE_MIN, TOP_P_MAX, TOP_P_MIN};

/// Rejects empty or whitespace-only text fields.
///
/// # Errors
/// Returns a [`garde::Error`] when `value` contains no non-whitespace characters.
pub(crate) fn non_blank(value: &str, _context: &()) -> garde::Result {
    if value.trim().is_empty() {
        return Err(garde::Error::new("must not be empty"));
    }
    Ok(())
}

/// Validates an optional `temperature` override, requiring a finite value in
/// [`TEMPERATURE_MIN`]..=[`TEMPERATURE_MAX`].
///
/// # Errors
/// Returns a [`garde::Error`] when `Some(temp)` is non-finite or outside `0.0..=2.0`.
pub(crate) fn optional_temperature(value: &Option<f32>, _context: &()) -> garde::Result {
    if let Some(temp) = value
        && (!temp.is_finite() || !(TEMPERATURE_MIN..=TEMPERATURE_MAX).contains(temp))
    {
        return Err(garde::Error::new("must be finite and between 0.0 and 2.0"));
    }
    Ok(())
}

/// Validates an optional `top_p` override, requiring a finite value in
/// (`TOP_P_MIN`, `TOP_P_MAX`].
///
/// # Errors
/// Returns a [`garde::Error`] when `Some(top_p)` is non-finite, `<= 0.0`, or `> 1.0`.
pub(crate) fn optional_top_p(value: &Option<f32>, _context: &()) -> garde::Result {
    if let Some(top_p) = value
        && (!top_p.is_finite() || *top_p <= TOP_P_MIN || *top_p > TOP_P_MAX)
    {
        return Err(garde::Error::new(
            "must be finite, greater than 0.0, and at most 1.0",
        ));
    }
    Ok(())
}
