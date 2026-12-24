password = "{= env.CONTROLLER_PASSWORD | mandatory("Set RSPAMD_CONTROLLER_PASSWORD") | pbkdf =}";
enable_password = "{= env.CONTROLLER_PASSWORD | mandatory("Set RSPAMD_CONTROLLER_PASSWORD") | pbkdf =}";
