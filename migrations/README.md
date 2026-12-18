# Schema migrations

Numbered SQL files, applied in order by the server at start (`PRAGMA user_version` holds the
number applied).  The server embeds them at build time.  Operator tools that write to the
database should read `user_version` and refuse a database newer or older than they know.

Never change what a released file does: add the next number.  Only the count is recorded, so a
comment can still be corrected.
