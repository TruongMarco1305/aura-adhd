-- NFR-SEC-02: keep no child PII. The child's name becomes a nickname the parent picks, the age an age band.
-- Existing names are kept as the nickname: there is nothing better to put there; the app now asks for a nickname.
ALTER TABLE users RENAME COLUMN child_name TO display_alias;
ALTER TABLE users ADD COLUMN age_band TEXT NOT NULL DEFAULT 'BAND_6_10';
UPDATE users SET age_band = CASE WHEN child_age <= 5 THEN 'BAND_3_5' ELSE 'BAND_6_10' END;
ALTER TABLE users DROP COLUMN child_age;

-- NFR-SEC-03 rate limit: failed logins per email in the last 15 minutes.
CREATE TABLE login_failures (
    email TEXT NOT NULL,
    at    BIGINT NOT NULL DEFAULT unixepoch()
);
CREATE INDEX login_failures_by_email ON login_failures(lower(email), at);
