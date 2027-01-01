//! Bodies made through Catallax's fitted body construction from exact builds, for tests.
//!
//! A test backend re-admits an exact result as one fitted body of the model, within the
//! default tolerance, so the app's fitted-body route is exercised.

use std::sync::Arc;

use catallax_app::{EvaluatedApplicationOutcome, NumericalOptions};
use catallax_numbers::{Decider, Refusal};
use catallax_recipe::Recipe;

/// `outcome` as a fitted body built within Catallax's default tolerance.
pub(crate) fn numerical(
    outcome: EvaluatedApplicationOutcome,
    recipe: &Recipe,
) -> Result<EvaluatedApplicationOutcome, Refusal> {
    let EvaluatedApplicationOutcome::Model(original) = outcome else {
        return Ok(outcome);
    };
    if original.checkpoint().is_none() {
        return Ok(EvaluatedApplicationOutcome::Model(original));
    }
    let options = NumericalOptions::default();
    let mut dec = Decider::default();
    let (result, _) =
        crate::RequestPolicy::Edit.run(|| -> Result<catallax_features::model_body::ModelBody, Refusal> {
            let candidate = catallax_features::general_sweep::prepare_recipe(recipe, options, &mut dec).map_err(
                |error| match error {
                    catallax_features::BuildError::Geometry { refusal, .. } => refusal,
                    other => Refusal::new("stand-in", format!("{other:?}")),
                },
            )?;
            let (checked, _) = candidate.admit(&mut dec)?;
            Ok(checked.body)
        });
    Ok(EvaluatedApplicationOutcome::Model(Arc::new(result?)))
}
