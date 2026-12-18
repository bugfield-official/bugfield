-- Private messages (ChatChannel_Private), kept for both players; data = ChatMsgData as the
-- receiver is sent it.  unread: 1 until the receiver opens the conversation.
CREATE TABLE private_chat (id INTEGER PRIMARY KEY, sender INTEGER NOT NULL, receiver INTEGER NOT NULL, sent_ms INTEGER NOT NULL, unread INTEGER NOT NULL, data BLOB NOT NULL);
CREATE INDEX private_chat_pair ON private_chat (sender, receiver, sent_ms);
CREATE INDEX private_chat_unread ON private_chat (receiver, unread);
