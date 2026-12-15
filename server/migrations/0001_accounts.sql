create table users (
    id uuid primary key,
    email text not null unique,
    name text,
    avatar_url text,
    created_at timestamptz not null default now()
);

create table identities (
    provider text not null,
    subject text not null,
    user_id uuid not null references users on delete cascade,
    created_at timestamptz not null default now(),
    primary key (provider, subject)
);

-- Device IDs aren't secret, so a device is only unique within its account: claiming someone
-- else's device ID only ever adds a row to your own account.
create table devices (
    user_id uuid not null references users on delete cascade,
    id uuid not null,
    name text not null,
    public_key text not null,
    platform text not null,
    version text not null,
    created_at timestamptz not null default now(),
    last_seen_at timestamptz not null default now(),
    revoked_at timestamptz,
    primary key (user_id, id)
);

create table sessions (
    id uuid primary key,
    user_id uuid not null,
    device_id uuid not null,
    access_hash text not null unique,
    access_expires_at timestamptz not null,
    refresh_hash text not null unique,
    previous_refresh_hash text unique,
    refresh_expires_at timestamptz not null,
    created_at timestamptz not null default now(),
    revoked_at timestamptz,
    foreign key (user_id, device_id) references devices (user_id, id) on delete cascade
);

create index sessions_device on sessions (user_id, device_id);

create table auth_requests (
    id uuid primary key,
    code_challenge text not null,
    redirect_uri text not null,
    client_state text not null,
    github_state text unique,
    expires_at timestamptz not null,
    completed_at timestamptz,
    created_at timestamptz not null default now()
);

create table auth_codes (
    code_hash text primary key,
    user_id uuid not null references users on delete cascade,
    code_challenge text not null,
    redirect_uri text not null,
    expires_at timestamptz not null,
    used_at timestamptz
);

create table email_tokens (
    token_hash text primary key,
    email text not null,
    request_id uuid not null references auth_requests on delete cascade,
    expires_at timestamptz not null,
    used_at timestamptz,
    created_at timestamptz not null default now()
);

create index email_tokens_email on email_tokens (email, created_at);
