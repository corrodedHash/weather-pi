"""Restrict command, shell and raw usage to explicitly reviewed exceptions."""

from __future__ import annotations

from typing import TYPE_CHECKING

from ansiblelint.rules import AnsibleLintRule

if TYPE_CHECKING:
    from ansiblelint.file_utils import Lintable
    from ansiblelint.utils import Task


class CommandAllowlistRule(AnsibleLintRule):
    """Disallow command, shell and raw unless the task is in the allowlist."""

    id = "command-allowlist"
    description = (
        "Use an Ansible builtin directly instead of command, shell or raw; "
        "add a reviewed exception to ansible/lint_rules/command_allowlist.py "
        "only when no builtin can do the job."
    )
    severity = "HIGH"
    tags = ["command-shell"]
    version_changed = "26.11.1"

    _allowlist = {
        (
            "roles/sd_preservation/tasks/main.yml",
            "Mount tmpfs entries from /etc/fstab",
            "command",
        ),
        (
            "roles/sd_preservation/handlers/main.yml",
            "Remount root filesystem",
            "command",
        ),
        (
            "roles/reverse_ssh/tasks/main.yml",
            "Generate reverse-ssh identity",
            "command",
        ),
        (
            "playbooks/weather-pi.yml",
            "Ensure Python 3 is available for Ansible modules",
            "raw",
        ),
    }

    def matchtask(
        self,
        task: Task,
        file: Lintable | None = None,
    ) -> bool | str:
        """Reject command-like actions that are not explicitly allowlisted."""
        module = task.action.rsplit(".", 1)[-1]
        if module not in {"command", "shell", "raw"}:
            return False

        path = str(file.path).replace("\\", "/") if file is not None else ""
        task_name = task.name or ""
        allowed = any(
            path.endswith(allowed_path)
            and task_name == allowed_name
            and module == allowed_module
            for allowed_path, allowed_name, allowed_module in self._allowlist
        )
        if allowed:
            return False
        return (
            f"ansible.builtin.{module} is not allowlisted; use a builtin module "
            "or add a reviewed exception in ansible/lint_rules/command_allowlist.py"
        )
