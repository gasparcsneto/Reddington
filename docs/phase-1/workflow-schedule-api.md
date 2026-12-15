# API de agendas de workflows

A API local exige sessão autenticada de operador. A sessão é
revalidada ao acessar o SQLite e, para mutações, antes do
commit. As respostas passam pelas regras de origem local e
`Cache-Control: no-store` da API. A configuração pode ser feita
com a supervisão desativada. Novas admissões automáticas exigem
`REDDINGTON_WORKFLOW_SCHEDULER=local` no servidor HTTP.
[Runtime](workflow-schedule-runtime.md) ·
[Contrato](workflow-schedule-contract.md)

| Método e caminho | Semântica |
| --- | --- |
| `GET /api/workflow-schedules` | Lista agendas por chave, com `items` e `next_after`. |
| `POST /api/workflow-schedules` | Cria uma agenda pausada na revisão 1 e retorna 201. |
| `GET /api/workflow-schedules/{key}` | Retorna `schedule`, `decisions` e `next_after`. |
| `POST /api/workflow-schedules/{key}/commands` | Aplica uma alteração à revisão esperada da agenda e retorna sua configuração atualizada. |
| `POST /api/workflows/{id}/revisions/{revision}/schedule-revocation` | Revoga a publicação especificada para futuras admissões agendadas e retorna 204. |

Para criar uma agenda `daily` associada à publicação 1 de
`review`, o corpo contém a chave e a definição. `interval_ms`
pode ser `null` para disparo único. O exemplo fixa o intervalo
em um dia a partir do horário UTC indicado.

```json
{
  "key": "daily",
  "definition": {
    "workflow_id": "review",
    "publication": 1,
    "schedule": {
      "anchor_ms": 4102444800000,
      "interval_ms": 86400000,
      "grace_ms": 60000,
      "misfire": "skip"
    }
  }
}
```

Para habilitar essa agenda, envie
`{"expected_revision":1,"change":{"command":"enable"}}`.
`pause` usa a mesma estrutura. `replace` acrescenta a definição
completa em `change.definition` e exige agenda pausada.
Comandos bem-sucedidos incrementam a revisão. Um comando com
revisão antiga, uma transição inválida, uma chave duplicada ou
uma revogação repetida retorna 409. Uma nova publicação do
workflow conserva a revisão escolhida anteriormente. A
revogação conserva execuções já admitidas e entradas manuais.

A lista usa `after` como chave exclusiva. O histórico usa
`after` como o primeiro horário UTC em milissegundos da última
decisão exibida. Ambas as rotas aceitam `limit` de 1 a 32,
com padrão 20. Use `next_after` da resposta para pedir a
próxima página. Quando `next_after` é `null`, a página é a
última. A decisão contém a revisão da agenda, a janela
avaliada, as contagens, o resultado e o ID da execução quando
houve admissão. Os registros internos de atores permanecem no
SQLite. A versão do esquema continua v20.

## Verificação

O teste publica duas revisões via HTTP, configura agendas pelo
operador, verifica o bloqueio de um perfil e de um token
encerrado, e disputa uma mesma alteração entre dois clientes.
O supervisor real gera as decisões de admissão e revogação,
um worker executa a publicação fixada e a leitura paginada
separa as duas decisões. Uma nova sessão após reiniciar o
servidor lê o mesmo histórico. O próximo incremento expõe a
administração dessas agendas no Studio.
[Rotas HTTP](../../src/workflow_schedule_api.rs) ·
[Teste em loopback](../../tests/workflow_schedule_api_smoke.py) ·
[Evidência](evidence/workflow-schedule-api.json) ·
[Checkpoint](../rades/workflow-schedule-api-state.json)
