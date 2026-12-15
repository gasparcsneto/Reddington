# Seleção de skills no Studio

O painel da aba Agent fica disponível para um perfil autenticado no
provedor `deterministic-local`. O Studio carrega o catálogo de concessões
do perfil e começa com `No skill`. Para anexar uma skill, o perfil escolhe a
revisão, aciona `Review skill` e confirma com `Use reviewed skill`.
Revisar a skill por si só não envia um turno.

A revisão mostra o identificador, a revisão, a geração da concessão,
o SHA-256 e o conteúdo literal de `SKILL.md`. O Studio usa texto simples
na prévia, de forma que marcação e links permanecem inertes. O cliente
envia somente a referência imutável e a geração para o turno. A API
verifica a identidade e a concessão atual na transação de admissão. O
resultado mostra a proveniência retornada no recibo do turno.

Se uma revogação ou troca de geração impedir a leitura ou admissão,
o Studio limpa a prévia e impede o reenvio com a seleção anterior.
Atualizar o catálogo exige escolher novamente uma revisão ou escolher
explicitamente `No skill`. O usuário pode seguir sem skill a qualquer
momento após o catálogo estar disponível. A administração por operadores evoluiu em um incremento posterior.
[Administração de skills](studio-skill-admin.md)

## Evidência reproduzível

`python3 tests/studio_skill_turn_smoke.py` usa Chromium, a API local,
SQLite temporário e sessões sintéticas de operador e perfil. Rode
`cargo build --locked` antes do teste. Os casos em 1440 × 900 e 390 × 844
verificam seleção e foco por teclado, revisão literal sem navegação,
turno com recibo de proveniência e requisição sem a cópia do documento.
O ensaio revoga e concede o mesmo digest com uma geração nova, confirma
que a tentativa antiga não adiciona um turno e exige uma escolha nova
antes do envio. Também confirma o envio sem skill e a ausência do painel
para o operador. O ensaio usa o provedor determinístico.

[Contrato e admissão do turno](skills-turn-context.md) ·
[Checkpoint RADES](../rades/studio-skill-turn-state.json)
