CREATE TABLE search_docs (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    message_id INTEGER NULL REFERENCES messages(id) ON DELETE CASCADE,
    title TEXT NOT NULL DEFAULT '',
    body TEXT NOT NULL DEFAULT ''
);

CREATE UNIQUE INDEX idx_search_docs_conversation_title
    ON search_docs(conversation_id)
    WHERE message_id IS NULL;

CREATE UNIQUE INDEX idx_search_docs_message
    ON search_docs(message_id)
    WHERE message_id IS NOT NULL;

CREATE INDEX idx_search_docs_conversation
    ON search_docs(conversation_id);

CREATE VIRTUAL TABLE search_fts USING fts5(
    title,
    body,
    content='search_docs',
    content_rowid='id',
    tokenize='unicode61 remove_diacritics 2'
);

CREATE TRIGGER search_docs_ai AFTER INSERT ON search_docs BEGIN
    INSERT INTO search_fts(rowid, title, body)
    VALUES (new.id, new.title, new.body);
END;

CREATE TRIGGER search_docs_ad AFTER DELETE ON search_docs BEGIN
    INSERT INTO search_fts(search_fts, rowid, title, body)
    VALUES ('delete', old.id, old.title, old.body);
END;

CREATE TRIGGER search_docs_au AFTER UPDATE ON search_docs BEGIN
    INSERT INTO search_fts(search_fts, rowid, title, body)
    VALUES ('delete', old.id, old.title, old.body);
    INSERT INTO search_fts(rowid, title, body)
    VALUES (new.id, new.title, new.body);
END;

CREATE TRIGGER conversations_search_ai AFTER INSERT ON conversations
WHEN new.deleted_at IS NULL BEGIN
    INSERT INTO search_docs(conversation_id, message_id, title, body)
    VALUES (
        new.id,
        NULL,
        replace(replace(new.title, char(2), ' '), char(3), ' '),
        ''
    );
END;

CREATE TRIGGER conversations_search_au_title AFTER UPDATE OF title ON conversations
WHEN new.deleted_at IS NULL AND old.title != new.title BEGIN
    UPDATE search_docs
    SET title = replace(replace(new.title, char(2), ' '), char(3), ' ')
    WHERE conversation_id = new.id AND message_id IS NULL;
END;

CREATE TRIGGER conversations_search_au_delete AFTER UPDATE OF deleted_at ON conversations
WHEN old.deleted_at IS NULL AND new.deleted_at IS NOT NULL BEGIN
    DELETE FROM search_docs WHERE conversation_id = new.id;
END;

CREATE TRIGGER messages_search_au_delete AFTER UPDATE OF deleted_at ON messages
WHEN old.deleted_at IS NULL AND new.deleted_at IS NOT NULL BEGIN
    DELETE FROM search_docs WHERE message_id = new.id;
END;

INSERT INTO search_docs(conversation_id, message_id, title, body)
SELECT
    id,
    NULL,
    replace(replace(title, char(2), ' '), char(3), ' '),
    ''
FROM conversations
WHERE deleted_at IS NULL;

INSERT INTO search_docs(conversation_id, message_id, title, body)
SELECT
    m.conversation_id,
    m.id,
    '',
    replace(replace(m.content, char(2), ' '), char(3), ' ')
FROM messages m
INNER JOIN conversations c ON c.id = m.conversation_id
WHERE m.deleted_at IS NULL AND c.deleted_at IS NULL;
