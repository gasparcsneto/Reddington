# API autenticada de compartilhamento de memória

Uma conta de perfil participa quando sua entrada em `REDDINGTON_AUTH_FILE`
possui `memory_affiliation`. O identificador deve seguir a gramática dos IDs
locais e ser único entre contas na configuração ativa. Ele fica do lado do
servidor e vincula a concessão à filiação daquele principal naquele perfil.
O operador mantém o identificador durante uma rotação de credencial da mesma
filiação e atribui um identificador novo ao reatribuir a conta. Sessões
existentes de perfis sem filiação continuam com sua memória privada.
O login informa a elegibilidade pelo campo booleano `memory_sharing`.
O Studio usa esse campo para mostrar o painel às contas participantes.
[Identidade](../../src/identity.rs) · [Contrato](profile-memory-sharing.md)

| Método e rota | Público e resultado |
| --- | --- |
| `GET /api/memory-shares/source/{key}` | Membro do perfil de origem. Retorna metadados da própria nota e a revisão a confirmar. |
| `POST /api/memory-shares` | Membro do perfil de origem. Emite uma concessão explícita e retorna seus metadados e o destinatário confirmado. |
| `GET /api/memory-shares` | Destinatário autenticado. Retorna até dez referências vigentes por página. |
| `GET /api/memory-shares/outgoing` | Membro do perfil de origem. Retorna até dez concessões vigentes emitidas pelo perfil, incluindo seus destinatários explícitos. |
| `GET /api/memory-shares/{id}` | Destinatário exato. Abre explicitamente o valor da nota e os metadados da concessão. |
| `DELETE /api/memory-shares/{id}` | Membro do perfil de origem. Revoga a concessão de forma idempotente. |
| `GET /api/memory-shares/audit` | Operador autenticado. Retorna até cem eventos em ordem de ID com `after` opcional. |

As listas do perfil aceitam `?after=<next_after>` e retornam `items` e
`next_after`. Para emissão, o JSON aceita `key`, `revision`, `recipient`,
`recipient_profile`, `usage`, `expires_ms` e `request_key`, com limite
de 4.096 bytes. `recipient` é o ID da conta no perfil indicado. O servidor
resolve a filiação a partir da configuração, sem recebê-la do cliente.
`usage` aceita `read` ou `read_and_local_turn`. O segundo valor registra a
permissão prevista no contrato para uma futura admissão local. A API deste
lote libera leitura explícita e mantém `recall_key` no perfil privado.

A barreira de identidade revalida sessões em cada operação. O acesso por
outro usuário do mesmo perfil, a referência ausente, a expirável já vencida
e a revogada recebem o mesmo `404` na leitura autenticada do destinatário.
Um login ausente, encerrado ou substituído recebe `401` no ingresso. A API
recusa com `403` o modo legado, os perfis sem filiação e o papel operador
nas rotas de leitura ou de concessão. A resposta usa `Cache-Control: no-store`.
Os erros de JSON usam campos estáveis e as rotas privadas mantêm seus escopos.
[Códigos e handlers](../../src/memory_sharing_api.rs)

O SQLite v12 registra emissão e revogação na mesma transação da concessão.
O evento contém ID de auditoria, ID opaco da concessão, ator, perfil de
origem, operação e horário. A deduplicação evita eventos adicionais quando
uma emissão ou revogação é repetida. A coleta periódica do servidor remove
concessões expiradas em lotes. Os catálogos já filtram prazos e filiações na
consulta. O backup gerenciado v11 ou v12 revoga as concessões na cópia.
[Store e auditoria](../../src/memory_sharing.rs) · [Backup](../../src/backup.rs)

## Verificação

Após `cargo build --locked`, execute `python3 tests/memory_sharing_api_smoke.py`.
O ensaio integrado à CI verifica contas do mesmo perfil, origem, operador,
modo legado, prazo, rotação de filiação após reinício, revogação concorrente
com leitura, logout e eventos sanitizados. Os casos Rust verificam que uma
falha da auditoria desfaz a operação e que um backup v11 conserva sua
proteção ao migrar para v12.
[Ensaio HTTP](../../tests/memory_sharing_api_smoke.py) ·
[Evidências](evidence/profile-memory-sharing-api.json) ·
[Checkpoint](../rades/profile-memory-sharing-api-state.json)
