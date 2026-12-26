{
  pkgs,
  installCommand ? "just install",
}:

''
  git config --replace-all wt.hook "direnv allow || true; ${installCommand} || true"

  # NOTE(2026-12-04): .git/config is not a GC root, and the delete hook below runs `nix store gc`. Root trash-cli in the git directory and point the config at that root, so the remover survives the collection it triggers.
  trash_root="$(git rev-parse --path-format=absolute --git-common-dir)/git-wt-trash-cli"
  if nix-store --add-root "$trash_root" --indirect --realize ${pkgs.trash-cli} >/dev/null; then
    quoted_root=''${trash_root//\'/\'\\\'\'}
    trash="'$quoted_root/bin/trash'"

    git config --replace-all wt.remover "$trash"

    git config --replace-all wt.deletehook "direnv revoke .envrc || true; $trash .direnv || true; nix store gc || true"
  else
    echo "git-wt: could not add a GC root for trash-cli; wt.remover and wt.deletehook are unchanged" >&2
  fi
  unset trash_root quoted_root trash
''
