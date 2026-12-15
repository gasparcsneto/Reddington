# API autenticada de rotinas

As rotas ficam sob `/api/agents/{profile}/routines/schedules`.
O segmento fixo `schedules` conserva a rota existente para sessões
de agentes que usam `routines` como identificador. O servidor
confere o perfil no caminho contra o da sessão vigente. Membros
do mesmo perfil compartilham a configuração da rotina. Operadores,
sessões de outros perfis e modo sem identidade não têm acesso. O
login é revalidado ao operar no store. As respostas carregam
`Cache-Control: no-store`.
[Rotas Rust](../../src/profile_routines_api.rs) ·
[Autoridade HTTP compartilhada](../../src/profile_resource_api.rs)

| Método e sufixo | Operação |
| --- | --- |
| `GET` na coleção | Lista definições com `after` por chave e `limit` |
| `POST` na coleção | Cria uma rotina pausada na revisão 1. Recebe `key` e `definition` |
| `GET /{key}` | Retorna a definição vigente e as três coleções do histórico |
| `POST /{key}/commands` | Aplica `enable`, `pause` ou `replace` pela revisão esperada |

A coleção é acessada sem barra final no caminho. Um comando
recebe `expected_revision` e `change`. `change` tem o campo
`command`. O comando `replace` recebe também `definition`,
estruturada como título e agenda com âncora UTC, intervalo
opcional, tolerância e política de perdas. O corpo máximo é
8 KiB. O adaptador rejeita campos desconhecidos no comando,
inclusive nos comandos de habilitação e pausa. Timestamps e
estado são validados no store. A criação responde com HTTP 201.
Um conflito de revisão ou transição responde com HTTP 409.
[Contrato da agenda](profile-routines-contract.md) ·
[Store SQLite](profile-routines-store.md)

A resposta do snapshot contém `routine`, `configurations`,
`decisions` e `occurrences`. Cada coleção contém `items` e
`next_after`. Os cursores `after_revision`, `after_decision_ms`
e `after_occurrence_ms` avançam coleções independentes. A
decisão usa o primeiro horário da janela e a ocorrência usa o
horário agendado. `limit` vale para cada coleção, com padrão
20 e intervalo de 1 a 100. Os cursores precisam ser inteiros
decimais. A API recusa parâmetros repetidos ou desconhecidos.
A trilha devolvida omite o ator. Títulos ficam na definição da
rotina e fora dos registros de histórico.

Os testes de loopback usam perfis vizinhos e dois membros
concorrentes do mesmo perfil, com sessão substituída, logout e
reinício do processo. As decisões e ocorrências unitárias usadas
para exercitar a resposta foram inseridas como fixture no banco
já migrado. O store Rust já qualifica a produção desses registros
em testes próprios. Esta API permite configuração e leitura. O
próximo incremento liga o planejador inerte a um supervisor
local. O teste confirmou que chamadas HTTP dessa API não
criaram workflows, turnos, delegações nem efeitos.
[Teste HTTP de loopback](../../tests/profile_routines_api_smoke.py) ·
[Evidência](evidence/profile-routines-api.json) ·
[Checkpoint](../rades/profile-routines-api-state.json)
