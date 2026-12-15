# Webhook HTTP local autenticado

`REDDINGTON_WORKFLOW_WEBHOOKS=local` registra as rotas de gerenciamento
por operador e de entrega de eventos no listener loopback já usado pelo
servidor. Sem a variável ou com `off`, o operador pode consultar o modo
e as operações de gerenciamento e entrega ficam desativadas. O servidor exige `REDDINGTON_AUTH_FILE` com pelo menos um
operador para a ativação. O processo dedicado de worker continua
consumindo a mesma fila durável.
[Contrato v1](workflow-webhook-contract.md) · [Store v21](workflow-webhook-store.md)

## Gerenciamento pelo operador

| Método e caminho | Resultado |
| --- | --- |
| `GET /api/workflow-webhook-mode` | Informa se o ingresso local está habilitado. |
| `GET /api/workflow-webhooks` | Lista metadados e `next_after`. Aceita `limit` de 1 a 32 e cursor exclusivo `after` pelo endpoint. |
| `POST /api/workflow-webhooks` | Cria um registro pausado para `endpoint`, `workflow_id` e `publication`. Responde 201. |
| `GET /api/workflow-webhooks/{endpoint}` | Consulta estado, geração, publicação fixada e presença de credencial. |
| `POST /api/workflow-webhooks/{endpoint}/commands` | Aplica `enable`, `rotate` ou `revoke` com `expected_generation`. |

Criação e rotação emitem um token base64url de 32 bytes da fonte de
entropia do sistema (`/dev/urandom` no ambiente qualificado). A resposta
de emissão contém `webhook` e `credential` e usa `Cache-Control:
no-store`. A consulta de registro e os demais comandos retornam apenas `webhook`.
O catálogo retorna `items` e `next_after` e expõe somente metadados.
A credencial de entrega tem autoridade apenas sobre o endpoint fixado.
A sessão autenticada do operador segue necessária para administrar o
registro e inspecionar as execuções. Guarde o token na configuração
privada do emissor e use rotação para substituí-lo.

## Entrega de eventos

`POST /api/webhooks/local/v1/{endpoint}` aceita um objeto UTF-8 com
`Content-Type: application/json`, `Authorization: Bearer <credencial>`
e `Idempotency-Key`. A conexão precisa vir de um endereço de loopback.
A rota aplica a validação existente de host e origem, recusa query
string, cabeçalhos de encaminhamento, credenciais e chaves duplicadas,
e codificação comprimida. O recurso é local. Mantenha o listener fora
de proxies ou túneis públicos.

O servidor verifica os metadados, tenta adquirir uma das oito vagas
locais e valida a credencial antes de ler o corpo. O limite de 60 KiB
vale para o tamanho anunciado e para a soma dos blocos recebidos. O
prazo de leitura é de cinco segundos. A reserva permanece associada à
operação SQLite até o término, inclusive se o cliente desconectar após
a admissão começar. A fila continua limitada a 128 execuções abertas
compartilhadas.

Uma admissão nova retorna `202` com `run_id`, `revision` e `reused`.
Repetir os mesmos bytes com a mesma chave recupera o recibo com `200`.
Diferença no corpo validado retorna `409`. Falta de capacidade retorna
`429`, sem consumir a chave. A resposta de erro de entrega usa códigos
fixos e mantém o evento e as credenciais fora do texto operacional. A
revogação confirmada antes da admissão impede a entrega pendente.

## Verificação

O teste usa conexões reais em loopback com o servidor e um worker
independente. Ele verifica emissão e rotação, revisão fixada, reentrega
depois de reiniciar, fila cheia, limite de corpo por blocos, prazo de
leitura e revogação concorrente. Oito conexões aguardando o corpo mantêm
as vagas ocupadas e a nona recebe `429` antes de enviar dados. O teste
verifica ausência de tokens nas respostas operacionais e nos arquivos
observados do servidor. A interface autenticada oferece configuração e
rotação com confirmação da publicação. [Studio](studio-workflow-webhooks.md)
[Teste de processo](../../tests/workflow_webhook_http_smoke.py) ·
[Evidência](evidence/workflow-webhook-http.json) ·
[Checkpoint](../rades/workflow-webhook-http-state.json)
