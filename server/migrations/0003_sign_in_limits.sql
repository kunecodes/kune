-- Refresh tokens that were replaced. One coming back means it leaked, except right after it was
-- replaced: then the reply with the new one got lost.
create table retired_refresh_tokens (
    token_hash text primary key,
    session_id uuid not null references sessions on delete cascade,
    retired_at timestamptz not null default now()
);

create index retired_refresh_tokens_session on retired_refresh_tokens (session_id);
create index retired_refresh_tokens_age on retired_refresh_tokens (retired_at);

-- When sign-in emails went out, for the limit on all of them. Apart from email_tokens, which
-- loses its rows when an account is deleted.
create table emails_sent (
    sent_at timestamptz not null default now()
);

create index emails_sent_at on emails_sent (sent_at);
