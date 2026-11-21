-- Z-E17-001: Postgres widens its 32-bit ID columns to bigint here. SQLite
-- integers are already 64-bit, so nothing to do.
select 1;
