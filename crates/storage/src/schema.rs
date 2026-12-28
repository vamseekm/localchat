//! Diesel table schemas and table relationships for the local SQLite database.

diesel::table! {
    attachments (id) {
        id -> Text,
        conversation_id -> Nullable<Text>,
        message_id -> Nullable<BigInt>,
        position -> Integer,
        filename -> Text,
        kind -> Text,
        media_type -> Text,
        size_bytes -> BigInt,
        extracted_chars -> BigInt,
        content_text -> Text,
        page_count -> Nullable<Integer>,
        truncated -> Bool,
        created_at -> BigInt,
        deleted_at -> Nullable<BigInt>,
        content_blob -> Nullable<Binary>,
        image_width -> Nullable<Integer>,
        image_height -> Nullable<Integer>,
    }
}

diesel::table! {
    conversations (id) {
        id -> Text,
        title -> Text,
        weight_id -> Nullable<Text>,
        created_at -> BigInt,
        updated_at -> BigInt,
        deleted_at -> Nullable<BigInt>,
        system_prompt -> Nullable<Text>,
        prompt_preset_id -> Nullable<Text>,
    }
}

diesel::table! {
    local_weights (id) {
        id -> Text,
        name -> Text,
        quantization -> Text,
        entry_path -> Text,
        files_json -> Text,
        size_bytes -> BigInt,
        active_label -> Text,
        created_at -> BigInt,
        updated_at -> BigInt,
        deleted_at -> Nullable<BigInt>,
        mmproj_path -> Nullable<Text>,
        mmproj_size_bytes -> Nullable<BigInt>,
    }
}

diesel::table! {
    mcp_servers (id) {
        id -> Text,
        name -> Text,
        command -> Text,
        args_json -> Text,
        cwd -> Nullable<Text>,
        env_json -> Text,
        timeout_secs -> Integer,
        enabled -> Bool,
        cached_tools_json -> Nullable<Text>,
        created_at -> BigInt,
        updated_at -> BigInt,
        deleted_at -> Nullable<BigInt>,
    }
}

diesel::table! {
    messages (id) {
        id -> BigInt,
        conversation_id -> Text,
        role -> Text,
        content -> Text,
        weights_name -> Nullable<Text>,
        created_at -> BigInt,
        deleted_at -> Nullable<BigInt>,
        sources_json -> Nullable<Text>,
    }
}

diesel::table! {
    prompt_presets (id) {
        id -> Text,
        name -> Text,
        prompt -> Text,
        created_at -> BigInt,
        updated_at -> BigInt,
        deleted_at -> Nullable<BigInt>,
    }
}

diesel::table! {
    search_docs (id) {
        id -> BigInt,
        conversation_id -> Text,
        message_id -> Nullable<BigInt>,
        title -> Text,
        body -> Text,
    }
}

diesel::table! {
    settings (id) {
        id -> Integer,
        active_weight_id -> Nullable<Text>,
        auto_load_last_weights -> Bool,
        active_conversation_id -> Nullable<Text>,
        system_prompt -> Nullable<Text>,
        temperature -> Float,
        top_p -> Float,
        updated_at -> BigInt,
        enable_thinking -> Bool,
        applied_selection_ticket -> BigInt,
        issued_selection_ticket -> BigInt,
        enable_web_search -> Bool,
        enable_python -> Bool,
        idle_unload_minutes -> Nullable<Integer>,
        context_length -> Integer,
        max_output_tokens -> Nullable<Integer>,
        kv_cache_quant -> Text,
        openai_api_enabled -> Bool,
        openai_api_require_key -> Bool,
        openai_api_key -> Nullable<Text>,
    }
}

diesel::joinable!(attachments -> conversations (conversation_id));
diesel::joinable!(attachments -> messages (message_id));
diesel::joinable!(conversations -> prompt_presets (prompt_preset_id));
diesel::joinable!(messages -> conversations (conversation_id));
diesel::joinable!(search_docs -> conversations (conversation_id));
diesel::joinable!(search_docs -> messages (message_id));
diesel::joinable!(settings -> conversations (active_conversation_id));

diesel::allow_tables_to_appear_in_same_query!(
    attachments,
    conversations,
    local_weights,
    mcp_servers,
    messages,
    prompt_presets,
    search_docs,
    settings
);
