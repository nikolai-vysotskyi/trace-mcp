CREATE TABLE users (
  id INT PRIMARY KEY,
  email TEXT NOT NULL
);

CREATE TEMP TABLE staging_users (
  id INT
);

CREATE OR REPLACE VIEW user_summary AS
SELECT id, email FROM users;

CREATE FUNCTION get_user(uid INT) RETURNS TABLE AS $$
BEGIN
  RETURN;
END;
$$ LANGUAGE plpgsql;

CREATE PROCEDURE archive_users() LANGUAGE sql AS $$ SELECT 1 $$;

CREATE UNIQUE INDEX idx_users_email ON users (email);

CREATE SCHEMA analytics;

CREATE TRIGGER trg_users_audit AFTER INSERT ON users FOR EACH ROW EXECUTE FUNCTION audit();

CREATE TYPE user_status AS ENUM ('active', 'disabled');
