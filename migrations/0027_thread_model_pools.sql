-- A thread can be bound to a model pool instead of one model. The thread keeps the pool; the member that
-- serves a turn is chosen when the turn starts (by the pool's policy, from the members that are available
-- then), and the turn keeps the member that served it, with the pool's name as it stood.
CREATE TABLE thread_model_pools (
    thread_id uuid PRIMARY KEY REFERENCES threads(node_id) ON DELETE CASCADE,
    pool_id uuid NOT NULL REFERENCES pools(id),
    bound_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX thread_model_pools_pool_idx ON thread_model_pools (pool_id, thread_id);

CREATE TABLE turn_model_pools (
    turn_id uuid PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE,
    pool_id uuid NOT NULL REFERENCES pools(id),
    pool_name text NOT NULL,
    policy text,
    provider_id uuid NOT NULL REFERENCES providers(id),
    model text NOT NULL,
    choice_id uuid
);
CREATE INDEX turn_model_pools_pool_idx ON turn_model_pools (pool_id, turn_id);
