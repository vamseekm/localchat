# `localchat` Domain Naming Rule

Extends [`_ks/code/general/rules/consistent-naming.md`](../../code/general/rules/consistent-naming.md) for `localchat`.

## Canonical Terminology
- Use **`weights`** as the canonical domain term for local GGUF model weights across every layer of the repository:
  - **Crates and code**: `crates/weights`, `WeightStore`, `CatalogWeight`, `ResolvedWeights`, `WeightError`, `WeightsFormat`, `WeightRecord`, `WeightsTarget`, `active_weight_id`, `auto_load_last_weights`.
  - **HTTP routes**: `/api/weights`, `/api/weights/{id}`, `/api/weights/{id}/{download,cancel,load}`.
  - **UI copy**: `Weights` navigation tab, weights catalog cards, and status text.
  - **Docs and comments**: `//!`, `///`, `//`, `README.md`, and `_ks/project/**`.
- Do not mix stale `model` / `models` synonyms (such as `ModelStore`, `/api/models`, `--models-dir`, `LOCALCHAT_MODEL`, or a `Models` tab) into `localchat`-owned interfaces.

## Allowed External Exceptions
Keep external `model` / `models` names only where required by third-party libraries or external storage/wire specifications:
- `llama_cpp_2::model::LlamaModel`
- `hf_hub` client `.model(owner, name)`
- Hugging Face Hub cache folder prefix `models--<owner>--<name>`
- `crates/storage/src/models.rs` (Diesel ORM row structs inside `crates/storage`, kept internal to the storage crate)
- OpenAI-compatible HTTP API specification (`/v1/models`, `/v1/models/{id}`, `/v1/chat/completions`, OpenAI wire fields such as `model`, and OpenAI DTOs under `crates/protocol/src/openai.rs` and `crates/api/src/openai/`)

## Verification
- After any terminology rename, search `crates/`, `tests/`, `README.md`, `justfile`, and `_ks/project/` to verify zero stale synonyms remain.
