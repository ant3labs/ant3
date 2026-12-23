Use shell.run for brief checks. For a long command use shell.start with background enabled when available. Save the session identifier, working directory and intended effect. Use shell.session list, status and logs in the same run. Check the exit code and expected output file. A launch receipt only confirms startup.

If the user adds information, reassess whether the command is useful, still in scope and safe to run alongside the revised plan. Continue useful independent work. Cancel the specific session if the user asks to stop, the scope no longer permits it or it would interfere. Verify the terminal state and any partial writes before restarting. Never run two mutating builds against the same outputs.

For a stalled build distinguish missing input, dependency resolution, a file lock and a hung test using bounded logs. Retry when the cause changes. If the session is lost, check for outputs and running work before submitting another job.
