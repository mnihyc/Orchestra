-- What a machine's report said changed in a program's sign-in since the engine last looked: the kind of the program
-- and what it now says (`signed_in` or `not_signed_in`). The report is stored with the previous one gone, so the
-- change is kept apart until the engine has acted on it (read the providers of that program at once, and release
-- the ones a refusal of the credential of before the login changed held). A change that arrives before the last
-- one was acted on replaces it for the same kind of program.
ALTER TABLE machines ADD COLUMN program_sign_in_changes jsonb NOT NULL DEFAULT '{}'::jsonb;
ALTER TABLE machines ADD CONSTRAINT machines_program_sign_in_changes_check CHECK (jsonb_typeof(program_sign_in_changes) = 'object');
COMMENT ON COLUMN machines.program_sign_in_changes IS 'Program kind -> signed_in or not_signed_in: what the last reports changed in a program''s sign-in and the engine has not acted on yet.';
