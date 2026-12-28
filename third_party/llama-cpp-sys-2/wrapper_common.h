#pragma once

#include "llama.cpp/include/llama.h"

#include <stdbool.h>
#include <stddef.h>

struct llama_model;
struct llama_sampler;
struct llama_rs_mtp_speculative;
struct llama_vocab;

#include "wrapper_utils.h"

#ifdef __cplusplus
extern "C" {
#endif

llama_rs_status llama_rs_json_schema_to_grammar(
    const char * schema_json,
    bool force_gbnf,
    char ** out_grammar);

struct llama_sampler * llama_rs_sampler_init_grammar(
    const struct llama_vocab * vocab,
    const char * grammar_str,
    const char * grammar_root);

struct llama_sampler * llama_rs_sampler_init_grammar_lazy(
    const struct llama_vocab * vocab,
    const char * grammar_str,
    const char * grammar_root,
    const char ** trigger_words,
    size_t num_trigger_words,
    const llama_token * trigger_tokens,
    size_t num_trigger_tokens);

struct llama_sampler * llama_rs_sampler_init_grammar_lazy_patterns(
    const struct llama_vocab * vocab,
    const char * grammar_str,
    const char * grammar_root,
    const char ** trigger_patterns,
    size_t num_trigger_patterns,
    const llama_token * trigger_tokens,
    size_t num_trigger_tokens);

llama_rs_status llama_rs_sampler_accept(struct llama_sampler * sampler, llama_token token);

// Fit model/context params to device memory (wraps llama.cpp's common_fit_params).
// Returns common_params_fit_status as an int: 0 = success, 1 = failure, 2 = error.
int llama_rs_fit_params(
    const char * path_model,
    struct llama_model_params * mparams,
    struct llama_context_params * cparams,
    float * tensor_split,
    struct llama_model_tensor_buft_override * tensor_buft_overrides,
    size_t * margins,
    uint32_t n_ctx_min,
    const void * extra,
    enum ggml_log_level log_level);

void llama_rs_memory_breakdown_print(const struct llama_context * ctx);

struct llama_rs_mtp_speculative * llama_rs_mtp_speculative_init(
    struct llama_context * ctx_tgt,
    struct llama_context * ctx_dft,
    int32_t n_max,
    int32_t n_min,
    float p_min);

void llama_rs_mtp_speculative_free(struct llama_rs_mtp_speculative * spec);

llama_rs_status llama_rs_mtp_speculative_begin(
    struct llama_rs_mtp_speculative * spec,
    const llama_token * prompt_tokens,
    size_t prompt_tokens_count);

llama_rs_status llama_rs_mtp_speculative_process(
    struct llama_rs_mtp_speculative * spec,
    const struct llama_batch * batch);

llama_rs_status llama_rs_mtp_speculative_draft(
    struct llama_rs_mtp_speculative * spec,
    llama_pos n_past,
    llama_token id_last,
    const llama_token * prompt_tokens,
    size_t prompt_tokens_count,
    llama_token * out_tokens,
    size_t out_tokens_capacity,
    size_t * out_tokens_count);

llama_rs_status llama_rs_mtp_speculative_accept(
    struct llama_rs_mtp_speculative * spec,
    uint16_t n_accepted);

void llama_rs_string_free(char * ptr);

struct llama_rs_chat_session;

struct llama_rs_chat_tool {
    const char * name;
    const char * description;
    const char * parameters_json;
};

struct llama_rs_chat_tool_call {
    const char * id;
    const char * name;
    const char * arguments_json;
};

struct llama_rs_chat_message {
    const char * role;
    const char * content;
    const char * tool_name;
    const char * tool_call_id;
    const struct llama_rs_chat_tool_call * tool_calls;
    size_t num_tool_calls;
};

struct llama_rs_chat_session * llama_rs_chat_session_init(
    const char * chat_template,
    const char * bos_token,
    const char * eos_token,
    const struct llama_rs_chat_message * messages,
    size_t num_messages,
    const struct llama_rs_chat_tool * tools,
    size_t num_tools,
    const char * fallback_tools_prompt,
    bool enable_thinking,
    bool add_generation_prompt,
    char ** out_error);

void llama_rs_chat_session_free(struct llama_rs_chat_session * session);

const char * llama_rs_chat_session_prompt(const struct llama_rs_chat_session * session);

const char * llama_rs_chat_session_grammar(const struct llama_rs_chat_session * session);

bool llama_rs_chat_session_grammar_lazy(const struct llama_rs_chat_session * session);

bool llama_rs_chat_session_supports_tools(const struct llama_rs_chat_session * session);

size_t llama_rs_chat_session_preserved_tokens_count(
    const struct llama_rs_chat_session * session);

const char * llama_rs_chat_session_preserved_token(
    const struct llama_rs_chat_session * session,
    size_t index);

size_t llama_rs_chat_session_additional_stops_count(
    const struct llama_rs_chat_session * session);

const char * llama_rs_chat_session_additional_stop(
    const struct llama_rs_chat_session * session,
    size_t index);

llama_rs_status llama_rs_chat_session_feed(
    struct llama_rs_chat_session * session,
    const char * text,
    llama_token token,
    bool is_final,
    char ** out_reasoning_delta,
    char ** out_content_delta,
    char ** out_tool_calls_json);

#ifdef __cplusplus
}
#endif
