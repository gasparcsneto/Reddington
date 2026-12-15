# API autenticada de entrega local de rotinas

As rotas usam um perfil em `/api/agents/{profile}/routines`.
A sessão vigente deve ser de membro do mesmo perfil.
Operadores, perfis vizinhos e modo sem identidade recebem
recusa. A camada de acesso revalida a sessão para a operação
no store. As respostas HTTP usam `Cache-Control: no-store`.
[Implementação HTTP](../../src/profile_routine_delivery_api.rs) ·
[Store e modelo de recuperação](profile-routines-delivery-store.md)

| Método e sufixo | Operação |
| --- | --- |
| `GET /schedules/{key}/delivery` | Lê a última concessão, ativa ou revogada. Retorna `null` se a rotina existir sem concessão |
| `POST /schedules/{key}/delivery` | Autoriza ou revoga um vínculo de entrega pela geração esperada |
| `GET /inbox` | Consulta a caixa local do perfil por cursor `after` e `limit` |

O corpo de comando tem até 2 KiB e contém
`expected_generation` e `change`. `change.command` vale
`authorize` ou `revoke`. A autorização requer
`change.policy` igual a `on_time` ou `all_occurrences`.
A revogação usa somente o comando em `change`. A primeira
autorização usa geração esperada 0. Para autorizar novamente
depois de revogar, use a geração revogada. A próxima
concessão recebe a geração seguinte. Uma concessão ativa
ou uma geração divergente impede a autorização e responde
HTTP 409. O servidor determina o único destino, a caixa
SQLite do membro. Campos desconhecidos, como um destino
fornecido pelo cliente, são recusados.

A resposta de concessão contém `generation`, `policy`,
`authorized_ms`, `revoked_ms` e `revocation_reason`.
A caixa devolve `items` e `next_after`. Cada item apresenta
`id`, `routine_key`, `scheduled_ms`, `kind` e
`published_ms`. A ordenação usa o ID de inserção. Passe o
`next_after` como `after` para avançar. O padrão é de 20
itens, com intervalo de 1 a 32. Parâmetros repetidos,
desconhecidos ou fora da faixa são recusados. A revogação
fecha a concessão e preserva itens já publicados.

## Validação

O teste de loopback usa dois membros do mesmo perfil com
escritas concorrentes e valida o isolamento de um perfil
vizinho com a mesma chave de rotina. Os comandos de concessão
e revogação passam pelo HTTP. O teste adianta apenas os
horários das agendas no banco de teste antes de iniciar o
supervisor. O processo real grava as ocorrências e publica
os itens, que são lidos pela API da caixa. A verificação
também cobre rejeição de destino, troca e revogação de sessão,
paginação, ausência de despacho e preservação do histórico
depois de revogar.

O próximo incremento é a interface para revisar concessões,
revogar e consultar a caixa local no Studio.
[Teste HTTP](../../tests/profile_routine_delivery_api_smoke.py) ·
[Evidência](evidence/profile-routines-delivery-api.json) ·
[Checkpoint](../rades/profile-routines-delivery-api-state.json)
