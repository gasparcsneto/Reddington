# Administração de skills no Studio

A seção `Manage skills` usa uma sessão de operador autenticado.
O formulário cria um pacote v1 com identificador, título e Markdown.
Para a primeira revisão, o operador informa head zero. Para criar
uma revisão seguinte, informa o head que espera encontrar. O servidor
valida o pacote e devolve a referência imutável com SHA-256.

O Studio abre a revisão salva, exibe o texto literal e mostra quem
a submeteu e, se publicada, quem a publicou. Publicar é uma ação
explícita sobre a referência revisada. Um operador também pode abrir uma
revisão existente por identificador, número e digest. A descoberta
administrativa de referências existentes fica para o próximo lote.

Ao administrar acesso, o operador escolhe um perfil por ID e consulta
a concessão atual antes de alterá-la. O Studio exibe a geração e a
referência concedida. Conceder usa a revisão publicada em inspeção.
Revogar usa o vínculo exibido. Cada alteração inclui a geração consultada.
Uma concorrência invalida a vista, que precisa ser consultada novamente.
O Studio não reaplica automaticamente uma alteração rejeitada.

O conteúdo de uma skill fica em texto simples na revisão. As permissões
continuam derivadas de identidades e concessões validadas pela API.
O perfil autenticado recebe somente o catálogo concedido e pode revisar
a revisão em separado antes de selecioná-la para um turno.

## Evidência reproduzível

Rode `cargo build --locked` e
`python3 tests/studio_skill_admin_smoke.py` com Playwright e Chromium.
O teste opera em loopback com SQLite temporário e três contas sintéticas.
Em 1440 × 900 e 390 × 844, dois operadores independentes revisam pela
interface. O primeiro publica e concede. O segundo tenta usar a geração
anterior, recebe a recusa, consulta novamente e revoga a concessão.
O perfil exerce leitura, envio de um turno determinístico e recusa
de um novo turno após revogação. O teste compara a trilha de auditoria
com as quatro alterações efetivadas, verifica foco por teclado,
markup inerte e a ausência de controles administrativos para o perfil.

[Registro HTTP](skills-api.md) ·
[Seleção no turno](studio-skill-turn.md) ·
[Checkpoint RADES](../rades/studio-skill-admin-state.json)
