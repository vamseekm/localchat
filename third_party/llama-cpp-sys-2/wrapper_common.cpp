#include "wrapper_common.h"

#include <cstdlib>
#include <cstring>
#include <exception>
#include <memory>
#include <string>
#include <stdint.h>
#include <vector>

#include "llama.cpp/common/chat.h"
#include "llama.cpp/common/common.h"
#include "llama.cpp/common/fit.h"
#include "llama.cpp/common/json.h"
#include "llama.cpp/common/json-schema-to-grammar.h"
#include "llama.cpp/common/speculative.h"
#include "llama.cpp/include/llama.h"
#include "wrapper_utils.h"

extern "C" llama_rs_status llama_rs_json_schema_to_grammar(
    const char * schema_json,
    bool force_gbnf,
    char ** out_grammar) {
    if (!schema_json || !out_grammar) {
        return LLAMA_RS_STATUS_INVALID_ARGUMENT;
    }

    *out_grammar = nullptr;
    try {
        const auto schema = common_json::parse(schema_json);
        const auto grammar = json_schema_to_grammar(schema, force_gbnf);
        *out_grammar = llama_rs_dup_string(grammar);
        return *out_grammar ? LLAMA_RS_STATUS_OK : LLAMA_RS_STATUS_ALLOCATION_FAILED;
    } catch (const std::exception &) {
        return LLAMA_RS_STATUS_EXCEPTION;
    }
}

extern "C" void llama_rs_string_free(char * ptr) {
    if (ptr) {
        std::free(ptr);
    }
}

extern "C" struct llama_sampler * llama_rs_sampler_init_grammar(
    const struct llama_vocab * vocab,
    const char * grammar_str,
    const char * grammar_root) {
    try {
        return llama_sampler_init_grammar(vocab, grammar_str, grammar_root);
    } catch (...) {
        return nullptr;
    }
}

extern "C" struct llama_sampler * llama_rs_sampler_init_grammar_lazy(
    const struct llama_vocab * vocab,
    const char * grammar_str,
    const char * grammar_root,
    const char ** trigger_words,
    size_t num_trigger_words,
    const llama_token * trigger_tokens,
    size_t num_trigger_tokens) {
    try {
        std::vector<std::string> trigger_patterns;
        trigger_patterns.reserve(num_trigger_words);
        for (size_t i = 0; i < num_trigger_words; ++i) {
            const char * word = trigger_words ? trigger_words[i] : nullptr;
            if (word && word[0] != '\0') {
                trigger_patterns.push_back(regex_escape(word));
            }
        }
        std::vector<const char *> trigger_patterns_c;
        trigger_patterns_c.reserve(trigger_patterns.size());
        for (const auto & pattern : trigger_patterns) {
            trigger_patterns_c.push_back(pattern.c_str());
        }
        return llama_sampler_init_grammar_lazy_patterns(
            vocab,
            grammar_str,
            grammar_root,
            trigger_patterns_c.data(),
            trigger_patterns_c.size(),
            trigger_tokens,
            num_trigger_tokens);
    } catch (...) {
        return nullptr;
    }
}

extern "C" struct llama_sampler * llama_rs_sampler_init_grammar_lazy_patterns(
    const struct llama_vocab * vocab,
    const char * grammar_str,
    const char * grammar_root,
    const char ** trigger_patterns,
    size_t num_trigger_patterns,
    const llama_token * trigger_tokens,
    size_t num_trigger_tokens) {
    try {
        return llama_sampler_init_grammar_lazy_patterns(
            vocab,
            grammar_str,
            grammar_root,
            trigger_patterns,
            num_trigger_patterns,
            trigger_tokens,
            num_trigger_tokens);
    } catch (...) {
        return nullptr;
    }
}

extern "C" llama_rs_status llama_rs_sampler_accept(struct llama_sampler * sampler, llama_token token) {
    if (!sampler) {
        return LLAMA_RS_STATUS_INVALID_ARGUMENT;
    }
    try {
        llama_sampler_accept(sampler, token);
        return LLAMA_RS_STATUS_OK;
    } catch (const std::exception &) {
        return LLAMA_RS_STATUS_EXCEPTION;
    } catch (...) {
        return LLAMA_RS_STATUS_EXCEPTION;
    }
}

// Adapt the single model path to the path list required by llama.cpp v1.0.0's
// common_fit_params (a C++ symbol in libcommon).
// Returns common_params_fit_status as an int: 0 = success, 1 = failure, 2 = error.
extern "C" int llama_rs_fit_params(
    const char * path_model,
    struct llama_model_params * mparams,
    struct llama_context_params * cparams,
    float * tensor_split,
    struct llama_model_tensor_buft_override * tensor_buft_overrides,
    size_t * margins,
    uint32_t n_ctx_min,
    const void * extra,
    enum ggml_log_level log_level) {
    return static_cast<int>(common_fit_params(
        std::vector<std::string>{path_model},
        mparams,
        cparams,
        tensor_split,
        tensor_buft_overrides,
        margins,
        n_ctx_min,
        static_cast<const common_fit_extra_model *>(extra),
        log_level));
}

extern "C" void llama_rs_memory_breakdown_print(const struct llama_context * ctx) {
    common_memory_breakdown_print(ctx);
}

struct llama_rs_mtp_speculative {
    common_params_speculative params;
    common_speculative * spec = nullptr;
    common_batch batch;
    std::vector<llama_token> prompt;
    std::vector<llama_token> draft;
    size_t last_draft_len = 0;
    bool draft_pending = false;
};

static constexpr llama_seq_id LLAMA_RS_MTP_SEQ_ID = 0;

static bool llama_rs_mtp_batch_compatible(const struct llama_batch & batch) {
    if (batch.n_tokens <= 0 || !batch.token || batch.embd || !batch.pos || !batch.n_seq_id ||
        !batch.seq_id) {
        return false;
    }
    for (int32_t k = 0; k < batch.n_tokens; ++k) {
        if (batch.n_seq_id[k] != 1 || !batch.seq_id[k] ||
            batch.seq_id[k][0] != LLAMA_RS_MTP_SEQ_ID) {
            return false;
        }
    }
    return true;
}

static void llama_rs_assign_tokens(
    std::vector<llama_token> & dst,
    const llama_token * tokens,
    size_t count) {
    if (count == 0) {
        dst.clear();
        return;
    }
    dst.assign(tokens, tokens + count);
}

extern "C" struct llama_rs_mtp_speculative * llama_rs_mtp_speculative_init(
    struct llama_context * ctx_tgt,
    struct llama_context * ctx_dft,
    int32_t n_max,
    int32_t n_min,
    float p_min) {
    if (!ctx_tgt || !ctx_dft || n_max <= 0 || n_min < 0 || n_min > n_max) {
        return nullptr;
    }

    try {
        auto wrapper = std::make_unique<llama_rs_mtp_speculative>();
        wrapper->params.types = { COMMON_SPECULATIVE_TYPE_DRAFT_MTP };
        wrapper->params.draft.ctx_tgt = ctx_tgt;
        wrapper->params.draft.ctx_dft = ctx_dft;
        wrapper->params.draft.n_max = n_max;
        wrapper->params.draft.n_min = n_min;
        wrapper->params.draft.p_min = p_min;
        wrapper->batch = common_batch(ctx_tgt);

        wrapper->spec = common_speculative_init(wrapper->params, 1);
        if (!wrapper->spec) {
            return nullptr;
        }

        return wrapper.release();
    } catch (...) {
        return nullptr;
    }
}

extern "C" void llama_rs_mtp_speculative_free(struct llama_rs_mtp_speculative * spec) {
    if (!spec) {
        return;
    }
    if (spec->spec) {
        common_speculative_free(spec->spec);
        spec->spec = nullptr;
    }
    delete spec;
}

extern "C" llama_rs_status llama_rs_mtp_speculative_begin(
    struct llama_rs_mtp_speculative * spec,
    const llama_token * prompt_tokens,
    size_t prompt_tokens_count) {
    if (!spec || !spec->spec || (!prompt_tokens && prompt_tokens_count > 0)) {
        return LLAMA_RS_STATUS_INVALID_ARGUMENT;
    }

    try {
        llama_rs_assign_tokens(spec->prompt, prompt_tokens, prompt_tokens_count);
        spec->last_draft_len = 0;
        spec->draft_pending = false;
        common_speculative_begin(spec->spec, LLAMA_RS_MTP_SEQ_ID, spec->prompt);
        return LLAMA_RS_STATUS_OK;
    } catch (...) {
        return LLAMA_RS_STATUS_EXCEPTION;
    }
}

extern "C" llama_rs_status llama_rs_mtp_speculative_process(
    struct llama_rs_mtp_speculative * spec,
    const struct llama_batch * batch) {
    if (!spec || !spec->spec || !batch) {
        return LLAMA_RS_STATUS_INVALID_ARGUMENT;
    }
    if (!llama_rs_mtp_batch_compatible(*batch)) {
        return LLAMA_RS_STATUS_INVALID_ARGUMENT;
    }

    try {
        spec->batch.clear();
        for (int32_t k = 0; k < batch->n_tokens; ++k) {
            const bool output = batch->logits ? batch->logits[k] != 0 : k == batch->n_tokens - 1;
            spec->batch.add(batch->token[k], batch->pos[k], LLAMA_RS_MTP_SEQ_ID, output);
        }
        return common_speculative_process(spec->spec, spec->batch)
            ? LLAMA_RS_STATUS_OK
            : LLAMA_RS_STATUS_EXCEPTION;
    } catch (...) {
        return LLAMA_RS_STATUS_EXCEPTION;
    }
}

extern "C" llama_rs_status llama_rs_mtp_speculative_draft(
    struct llama_rs_mtp_speculative * spec,
    llama_pos n_past,
    llama_token id_last,
    const llama_token * prompt_tokens,
    size_t prompt_tokens_count,
    llama_token * out_tokens,
    size_t out_tokens_capacity,
    size_t * out_tokens_count) {
    if (!spec || !spec->spec || (!prompt_tokens && prompt_tokens_count > 0) ||
        !out_tokens_count || n_past < 0) {
        return LLAMA_RS_STATUS_INVALID_ARGUMENT;
    }

    try {
        if (spec->draft_pending) {
            return LLAMA_RS_STATUS_INVALID_ARGUMENT;
        }
        llama_rs_assign_tokens(spec->prompt, prompt_tokens, prompt_tokens_count);
        spec->draft.clear();
        spec->last_draft_len = 0;

        auto & params = common_speculative_get_draft_params(spec->spec, LLAMA_RS_MTP_SEQ_ID);
        params = {
            true,
            spec->params.draft.n_max,
            n_past,
            id_last,
            &spec->prompt,
            &spec->draft,
        };

        common_speculative_draft(spec->spec);

        *out_tokens_count = spec->draft.size();
        if (spec->draft.size() > out_tokens_capacity) {
            return LLAMA_RS_STATUS_ALLOCATION_FAILED;
        }
        if (!spec->draft.empty() && !out_tokens) {
            return LLAMA_RS_STATUS_INVALID_ARGUMENT;
        }
        if (!spec->draft.empty()) {
            std::memcpy(out_tokens, spec->draft.data(), spec->draft.size() * sizeof(llama_token));
        }
        spec->last_draft_len = spec->draft.size();
        spec->draft_pending = !spec->draft.empty();
        return LLAMA_RS_STATUS_OK;
    } catch (...) {
        return LLAMA_RS_STATUS_EXCEPTION;
    }
}

extern "C" llama_rs_status llama_rs_mtp_speculative_accept(
    struct llama_rs_mtp_speculative * spec,
    uint16_t n_accepted) {
    if (!spec || !spec->spec) {
        return LLAMA_RS_STATUS_INVALID_ARGUMENT;
    }
    if (!spec->draft_pending || n_accepted > spec->last_draft_len) {
        return LLAMA_RS_STATUS_INVALID_ARGUMENT;
    }

    try {
        common_speculative_accept(spec->spec, LLAMA_RS_MTP_SEQ_ID, n_accepted);
        spec->last_draft_len = 0;
        spec->draft_pending = false;
        return LLAMA_RS_STATUS_OK;
    } catch (...) {
        return LLAMA_RS_STATUS_EXCEPTION;
    }
}

struct llama_rs_chat_session {
    common_chat_templates_ptr tmpls;
    common_chat_params params;
    common_chat_parser_params parser_params;
    common_chat_input input;
    std::string prompt;
    std::string emitted_reasoning;
    std::string emitted_content;
    bool supports_tools = false;
    bool finished = false;
};

static std::string llama_rs_select_reasoning_effort(
    const common_chat_templates * tmpls,
    bool enable_thinking) {
    const auto caps = common_chat_templates_get_caps(tmpls);
    if (!caps.contains("reasoning_effort_levels") || !caps["reasoning_effort_levels"].is_array()) {
        return std::string();
    }
    std::vector<std::string> levels;
    for (const auto & item : caps["reasoning_effort_levels"]) {
        if (item.is_string()) {
            levels.push_back(item.get<std::string>());
        }
    }
    if (levels.empty()) {
        return std::string();
    }
    const auto has = [&](const char * needle) {
        for (const auto & level : levels) {
            if (level == needle) {
                return true;
            }
        }
        return false;
    };
    if (enable_thinking) {
        if (has("high")) {
            return "high";
        }
        if (has("medium")) {
            return "medium";
        }
        return levels.back();
    }
    if (has("off")) {
        return "off";
    }
    if (has("none")) {
        return "none";
    }
    if (has("low")) {
        return "low";
    }
    return levels.front();
}

static std::string llama_rs_monotonic_delta(std::string & emitted, const std::string & current) {
    if (current.size() > emitted.size() && current.compare(0, emitted.size(), emitted) == 0) {
        std::string delta = current.substr(emitted.size());
        emitted = current;
        return delta;
    }
    return std::string();
}

static std::string llama_rs_format_fallback_tool_call(const common_chat_tool_call & tc) {
    common_json obj = common_json::object();
    obj["name"] = tc.name;
    try {
        obj["arguments"] = common_json::parse(tc.arguments);
    } catch (const std::exception &) {
        obj["arguments"] = tc.arguments;
    }
    return std::string("<tool_call>\n") + obj.dump() + "\n</tool_call>";
}

extern "C" struct llama_rs_chat_session * llama_rs_chat_session_init(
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
    char ** out_error) {
    if (out_error) {
        *out_error = nullptr;
    }
    if (num_messages > 0 && !messages) {
        if (out_error) {
            *out_error = llama_rs_dup_string("messages pointer was null");
        }
        return nullptr;
    }
    if (num_tools > 0 && !tools) {
        if (out_error) {
            *out_error = llama_rs_dup_string("tools pointer was null");
        }
        return nullptr;
    }

    try {
        std::string tmpl_str = chat_template ? std::string(chat_template) : std::string();
        if (tmpl_str.empty()) {
            tmpl_str = "chatml";
        }
        std::string bos_str = bos_token ? std::string(bos_token) : std::string();
        std::string eos_str = eos_token ? std::string(eos_token) : std::string();

        auto session = std::make_unique<llama_rs_chat_session>();
        session->tmpls = common_chat_templates_init(nullptr, tmpl_str, bos_str, eos_str);

        const auto caps = common_chat_templates_get_caps(session->tmpls.get());
        const bool supports_tools =
            caps.contains("supports_tools") &&
            caps["supports_tools"].is_boolean() &&
            caps["supports_tools"].get<bool>();
        session->supports_tools = supports_tools;

        common_chat_templates_inputs inputs;
        inputs.use_jinja = true;
        inputs.add_generation_prompt = add_generation_prompt;
        inputs.enable_thinking = enable_thinking;
        inputs.reasoning_format = COMMON_REASONING_FORMAT_DEEPSEEK;

        if (num_tools > 0 && supports_tools) {
            inputs.tools.reserve(num_tools);
            for (size_t i = 0; i < num_tools; ++i) {
                common_chat_tool tool;
                tool.name = tools[i].name ? std::string(tools[i].name) : std::string();
                tool.description =
                    tools[i].description ? std::string(tools[i].description) : std::string();
                tool.parameters =
                    tools[i].parameters_json ? std::string(tools[i].parameters_json) : std::string("{}");
                inputs.tools.push_back(std::move(tool));
            }
            inputs.tool_choice = COMMON_CHAT_TOOL_CHOICE_AUTO;
            inputs.parallel_tool_calls = false;
        }

        inputs.messages.reserve(num_messages + 1);
        for (size_t i = 0; i < num_messages; ++i) {
            common_chat_msg msg;
            msg.role = messages[i].role ? std::string(messages[i].role) : std::string();
            msg.content = messages[i].content ? std::string(messages[i].content) : std::string();
            if (messages[i].tool_name) {
                msg.tool_name = std::string(messages[i].tool_name);
            }
            if (messages[i].tool_call_id) {
                msg.tool_call_id = std::string(messages[i].tool_call_id);
            }
            if (messages[i].num_tool_calls > 0 && messages[i].tool_calls) {
                msg.tool_calls.reserve(messages[i].num_tool_calls);
                for (size_t j = 0; j < messages[i].num_tool_calls; ++j) {
                    common_chat_tool_call tc;
                    tc.id = messages[i].tool_calls[j].id
                        ? std::string(messages[i].tool_calls[j].id)
                        : std::string();
                    tc.name = messages[i].tool_calls[j].name
                        ? std::string(messages[i].tool_calls[j].name)
                        : std::string();
                    tc.arguments = messages[i].tool_calls[j].arguments_json
                        ? std::string(messages[i].tool_calls[j].arguments_json)
                        : std::string("{}");
                    msg.tool_calls.push_back(std::move(tc));
                }
            }

            if (!supports_tools) {
                if (msg.role == "tool") {
                    msg.role = "user";
                    msg.content = std::string("<tool_response>\n") + msg.content + "\n</tool_response>";
                    msg.tool_name.clear();
                    msg.tool_call_id.clear();
                } else if (!msg.tool_calls.empty()) {
                    for (const auto & tc : msg.tool_calls) {
                        if (!msg.content.empty()) {
                            msg.content.push_back('\n');
                        }
                        msg.content += llama_rs_format_fallback_tool_call(tc);
                    }
                    msg.tool_calls.clear();
                }
            }

            inputs.messages.push_back(std::move(msg));
        }

        if (num_tools > 0 && !supports_tools && fallback_tools_prompt && fallback_tools_prompt[0] != '\0') {
            if (!inputs.messages.empty() && inputs.messages.front().role == "system") {
                if (!inputs.messages.front().content.empty()) {
                    inputs.messages.front().content += "\n\n";
                }
                inputs.messages.front().content += fallback_tools_prompt;
            } else {
                common_chat_msg sys_msg;
                sys_msg.role = "system";
                sys_msg.content = fallback_tools_prompt;
                inputs.messages.insert(inputs.messages.begin(), std::move(sys_msg));
            }
        }

        const std::string effort = llama_rs_select_reasoning_effort(session->tmpls.get(), enable_thinking);
        if (!effort.empty()) {
            inputs.chat_template_kwargs["reasoning_effort"] = std::string("\"") + effort + "\"";
        }

        try {
            session->params = common_chat_templates_apply(session->tmpls.get(), inputs);
        } catch (const std::exception &) {
            if (!inputs.chat_template_kwargs.empty()) {
                inputs.chat_template_kwargs.erase("reasoning_effort");
                try {
                    session->params = common_chat_templates_apply(session->tmpls.get(), inputs);
                } catch (const std::exception &) {
                    inputs.use_jinja = false;
                    session->params = common_chat_templates_apply(session->tmpls.get(), inputs);
                }
            } else {
                inputs.use_jinja = false;
                session->params = common_chat_templates_apply(session->tmpls.get(), inputs);
            }
        }

        session->prompt = session->params.prompt.str();
        session->parser_params.format = session->params.format;
        session->parser_params.debug = false;
        session->parser_params.parser = session->params.parser;
        session->parser_params.generation_prompt = common_chat_input(session->params.generation_prompt);
        return session.release();
    } catch (const std::exception & err) {
        if (out_error) {
            *out_error = llama_rs_dup_string(err.what());
        }
        return nullptr;
    } catch (...) {
        if (out_error) {
            *out_error = llama_rs_dup_string("unknown C++ exception in llama_rs_chat_session_init");
        }
        return nullptr;
    }
}

extern "C" void llama_rs_chat_session_free(struct llama_rs_chat_session * session) {
    delete session;
}

extern "C" const char * llama_rs_chat_session_prompt(const struct llama_rs_chat_session * session) {
    if (!session) {
        return nullptr;
    }
    return session->prompt.c_str();
}

extern "C" const char * llama_rs_chat_session_grammar(const struct llama_rs_chat_session * session) {
    if (!session || session->params.grammar.empty()) {
        return nullptr;
    }
    return session->params.grammar.c_str();
}

extern "C" bool llama_rs_chat_session_grammar_lazy(const struct llama_rs_chat_session * session) {
    if (!session) {
        return false;
    }
    return session->params.grammar_lazy;
}

extern "C" bool llama_rs_chat_session_supports_tools(
    const struct llama_rs_chat_session * session) {
    if (!session) {
        return false;
    }
    return session->supports_tools;
}

extern "C" size_t llama_rs_chat_session_preserved_tokens_count(
    const struct llama_rs_chat_session * session) {
    if (!session) {
        return 0;
    }
    return session->params.preserved_tokens.size();
}

extern "C" const char * llama_rs_chat_session_preserved_token(
    const struct llama_rs_chat_session * session,
    size_t index) {
    if (!session || index >= session->params.preserved_tokens.size()) {
        return nullptr;
    }
    return session->params.preserved_tokens[index].c_str();
}

extern "C" size_t llama_rs_chat_session_additional_stops_count(
    const struct llama_rs_chat_session * session) {
    if (!session) {
        return 0;
    }
    return session->params.additional_stops.size();
}

extern "C" const char * llama_rs_chat_session_additional_stop(
    const struct llama_rs_chat_session * session,
    size_t index) {
    if (!session || index >= session->params.additional_stops.size()) {
        return nullptr;
    }
    return session->params.additional_stops[index].c_str();
}

extern "C" llama_rs_status llama_rs_chat_session_feed(
    struct llama_rs_chat_session * session,
    const char * text,
    llama_token token,
    bool is_final,
    char ** out_reasoning_delta,
    char ** out_content_delta,
    char ** out_tool_calls_json) {
    if (!session || !out_reasoning_delta || !out_content_delta || !out_tool_calls_json) {
        return LLAMA_RS_STATUS_INVALID_ARGUMENT;
    }
    *out_reasoning_delta = nullptr;
    *out_content_delta = nullptr;
    *out_tool_calls_json = nullptr;

    try {
        if (text && text[0] != '\0') {
            session->input.append(std::string(text), token);
        }
        if (is_final) {
            session->finished = true;
        }
        const common_chat_msg parsed = common_chat_parse(
            session->input,
            !is_final,
            session->parser_params);

        const std::string reasoning_delta =
            llama_rs_monotonic_delta(session->emitted_reasoning, parsed.reasoning_content);
        const std::string content_delta =
            llama_rs_monotonic_delta(session->emitted_content, parsed.content);

        if (!reasoning_delta.empty()) {
            *out_reasoning_delta = llama_rs_dup_string(reasoning_delta);
            if (!*out_reasoning_delta) {
                return LLAMA_RS_STATUS_ALLOCATION_FAILED;
            }
        }
        if (!content_delta.empty()) {
            *out_content_delta = llama_rs_dup_string(content_delta);
            if (!*out_content_delta) {
                llama_rs_string_free(*out_reasoning_delta);
                *out_reasoning_delta = nullptr;
                return LLAMA_RS_STATUS_ALLOCATION_FAILED;
            }
        }
        if (is_final && !parsed.tool_calls.empty()) {
            common_json calls = common_json::array();
            for (const auto & tc : parsed.tool_calls) {
                common_json entry = common_json::object();
                entry["name"] = tc.name;
                entry["arguments"] = tc.arguments;
                if (!tc.id.empty()) {
                    entry["id"] = tc.id;
                }
                calls.push_back(std::move(entry));
            }
            *out_tool_calls_json = llama_rs_dup_string(calls.dump());
            if (!*out_tool_calls_json) {
                llama_rs_string_free(*out_reasoning_delta);
                llama_rs_string_free(*out_content_delta);
                *out_reasoning_delta = nullptr;
                *out_content_delta = nullptr;
                return LLAMA_RS_STATUS_ALLOCATION_FAILED;
            }
        }
        return LLAMA_RS_STATUS_OK;
    } catch (const std::exception &) {
        return LLAMA_RS_STATUS_EXCEPTION;
    } catch (...) {
        return LLAMA_RS_STATUS_EXCEPTION;
    }
}
