# F1-SKILLS-API · Publicação e acesso local autenticado

A API usa o cadastro local de identidades em `REDDINGTON_AUTH_FILE`.
O operador cadastra e publica o pacote revisado, depois concede sua
referência a um perfil configurado. O perfil consulta o catálogo e
apresenta a referência exata e a geração exibidas ao solicitar o texto.

## Rotas

| Sujeito | Operação | Entrada e resposta |
|---|---|---|
| Operador | `POST /api/skills/revisions?expected_head=0` | Pacote JSON v1 em até 128 KiB. `201` fornece a tripla exata `skill_id`, `revision`, `package_sha256`. Para outro rascunho da mesma skill, avance a partir do último número atribuído. |
| Operador | `GET /api/skills/revisions/{id}/{revision}?package_sha256={digest}` | `200` exibe o texto da revisão fixada e sua proveniência, inclusive ator de publicação quando registrado. |
| Operador | `POST /api/skills/publications` | A tripla exata recebida no cadastro e confirmada na inspeção. `201` confirma a publicação. Revisão obsoleta ou digest divergente retorna `409`. |
| Operador | `GET /api/skills/grants/{profile}/{id}` | `200` indica a referência atual e a geração. Um vínculo inexistente tem geração zero e referência vazia. |
| Operador | `PUT /api/skills/grants/{profile}/{id}` | O corpo de concessão contém `operation: "grant"`, `expected_generation`, `revision` e `package_sha256`. O corpo de revogação contém `operation: "revoke"` e `expected_generation`. `200` devolve a geração efetiva. |
| Operador | `GET /api/skills/events?after=0` | `200` retorna até cem eventos após o cursor `sequence`. A trilha contém ator, ação, referência, perfil, geração e horário. |
| Perfil | `GET /api/agents/{profile}/skills` | `200` lista título, referência e geração atuais das skills concedidas. |
| Perfil | `POST /api/agents/{profile}/skills/read` | Corpo com `reference` e `generation` obtidos do catálogo. `200` fornece o Markdown literal em um anexo marcado `untrusted_skill_text`. |

O cadastro entrega o corpo JSON original ao parser do registro. Campos
repetidos continuam detectáveis, e a resposta de limite de tamanho é
`413`. A concessão verifica a lista de perfis da configuração local. Uma
operação obsoleta de operador retorna `409`. A leitura por perfil fora
do vínculo, com referência antiga ou geração substituída, recebe
`403`. A autenticação de entrada retorna `401` para sessão ausente
ou encerrada. No modo legado, as operações do registro recebem
`403`. As respostas usam `Cache-Control: no-store`.

A camada de identidade restringe as rotas de perfil pelo parâmetro
`profile`. Depois de obter o acesso ao store, o handler revalida
a sessão sob a mesma barreira usada por logout e substituição de
login. A leitura confere a geração pedida e consulta o texto
sob a geração corrente do SQLite. Revogar e reconceder a mesma
revisão invalida pedidos antigos mesmo quando a referência permanece
idêntica. Auditoria e catálogo usam metadados, e o corpo da skill
sai somente na inspeção administrativa ou na leitura autorizada.
[Persistência e restauração](skills-store.md)

## Evidência

O ensaio HTTP com dados sintéticos em loopback verifica o fluxo
completo em um servidor real. Prova o limite de 128 KiB, recusa
de chaves repetidas, publicação separada da concessão, rotação de
revisão, acesso cruzado, logout, rejeição de geração anterior após
reconcessão e trilha sem Markdown ou credenciais. O teste de identidade
em Rust também verifica que um acesso capturado antes de substituir ou
encerrar a sessão perde a autoridade na barreira de leitura.

Reprodução com `cargo build --locked` e
`python3 tests/skills_api_smoke.py`. Os ensaios exercitam armazenamento
e HTTP local. O consumo de modelo fica para o lote de contexto.
[Teste HTTP](../../tests/skills_api_smoke.py) ·
[Teste de identidade](../../src/identity.rs)

## Retomada

`F1-SKILLS-TURN-CONTEXT` integra uma referência explícita e sua geração
ao turno de agente. O critério de aceitação inclui revalidar o vínculo
na admissão, carregar o texto em um anexo de confiança limitada,
preservar a referência no registro do turno e exercitar replay,
revogação e política de ferramentas com o provedor determinístico.
