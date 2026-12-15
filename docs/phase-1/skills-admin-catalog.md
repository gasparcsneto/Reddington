# Catálogo administrativo de skills

`GET /api/skills/revisions` lista até dez revisões para um operador
autenticado. Cada entrada inclui referência imutável com SHA-256, título,
origem, autor e horário da submissão e, quando houver, da publicação.
Os perfis continuam consultando suas concessões pelo catálogo próprio.

A API ordena por identificador e revisão numérica crescente. O campo
`next_after` contém o cursor da página seguinte ou `null` ao final.
O cliente o devolve como `?after=<cursor>`. Cada página lê o estado
corrente do SQLite. Atualizar a lista volta ao início, inclusive para
mostrar novas revisões que ficaram antes do cursor anterior.

No Studio, um operador abre `Manage skills` e `Saved revisions`.
A lista indica se a revisão está em rascunho ou publicada e quem a
submeteu. As ações de página preservam o foco para navegação por teclado.
Selecionar uma entrada chama a inspeção autenticada com a referência
exata, e só essa resposta traz o Markdown em texto literal. O formulário
para abrir uma referência conhecida continua disponível. Criar outra
revisão ainda exige o head esperado e publicar exige a revisão fixada.

## Evidência reproduzível

Execute `cargo build --locked` antes dos ensaios:

- `python3 tests/skills_api_smoke.py` cobre catálogo vazio, paginação que
  cruza revisões de uma mesma skill, proveniência, respostas sem Markdown,
  cursores inválidos, negação para perfil e modo legado e sessão encerrada.
- `python3 tests/studio_skill_admin_smoke.py` usa SQLite temporário,
  Chromium e identidades sintéticas em 1440 × 900 e 390 × 844. O operador
  encerra a sessão depois da publicação e reabre a revisão pela segunda
  página em uma autenticação nova. O ensaio confirma a referência enviada,
  o foco por teclado e que a lista por si só não chama a inspeção.

[Administração no Studio](studio-skill-admin.md) ·
[Checkpoint RADES](../rades/skills-admin-catalog-state.json)
