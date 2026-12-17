alter table devices add column accepts_remote boolean not null default false;
-- A name the user set wins over the one the device sends when it signs in again.
alter table devices add column renamed_at timestamptz;

-- Keys the account has retired: removed devices, and old keys a new identity replaced. Hosts
-- drop trust in these, so a device signing in with a new key never inherits the old one's trust.
create table device_key_revocations (
    user_id uuid not null references users on delete cascade,
    device_id uuid not null,
    public_key text not null,
    reason text not null check (reason in ('removed', 'key_replaced')),
    revoked_at timestamptz not null default now(),
    primary key (user_id, device_id, public_key)
);
