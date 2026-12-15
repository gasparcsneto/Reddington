# Ponte autenticada de inferência local

A operação local continua configurada por `REDDINGTON_LLAMA_PORT` e
`REDDINGTON_MODEL_BRIDGE`. Para habilitar perfis, defina
`REDDINGTON_MODEL_PROFILES` como uma lista de IDs configurados, separados
por vírgula. A concessão começa vazia. `REDDINGTON_MODEL_CONFIG_ID`
identifica a configuração no recibo e assume `llama-local` por padrão.
IDs desconhecidos ou repetidos na lista impedem a inicialização quando
a ponte está ativada.

| Operação autenticada | Comportamento |
|---|---|
| `GET /api/models` | Para um perfil habilitado, inclui o provedor com `turn_transport: "profile"`, streaming textual e anexos indisponíveis. |
| `POST /api/agents/{profile}/{session}/model-turns` | Recebe `request_key` e `input`. Uma tentativa nova retorna `202` e NDJSON com `started`, zero ou mais `text` e confirmação `finished` ou erro. Um pedido idêntico já admitido retorna `200` com `reused` e `turn`. Um pedido divergente retorna `409`. |
| `GET /api/agents/{profile}/{session}/model-turns/{request_key}` | Retorna o recibo privado e, no sucesso, o resultado confirmado. Aceita uma nova sessão de login no mesmo perfil, inclusive com a ponte desativada. |

O stream pertence ao login que iniciou a tentativa. Logout, substituição
de sessão ou conexão encerrada interrompem a ponte. O supervisor observa
o login mesmo sem saída e mantém a vaga até recolher o processo. O prazo
total é de 45 segundos. A vaga única é compartilhada com a rota de operador.
A fila de stream tem quatro eventos, com 128 frames de até 16 KiB e até
64 KiB de texto agregado. O prompt admite até 4.096 bytes UTF-8. O
adaptador incluído também impõe um limite próprio de tempo de vida.

A conclusão só sai no stream após a confirmação no SQLite. Um erro ou
cancelamento preserva o estado e o motivo da tentativa, sem gravar
fragmentos. Se a conexão acabar com o resultado já confirmado, o perfil
pode recuperá-lo pela consulta. Tentativas vencidas são encerradas na
recuperação de inicialização ou ao consultar um recibo vencido.
O adaptador rejeita deltas de ferramenta. Comandos, caminhos de processo e
destinos de rede não são campos de requisição.

Este incremento valida texto simples. A admissão de anexos depende de
evidência sobre o limite efetivo do contexto, inclusive o template e a
reserva de saída. O Studio usa essa rota para inferência por perfil. [Ensaio com GGUF real](studio-profile-inference.md)

## Evidência reproduzível

- `cargo build --locked` e `python3 tests/profile_inference_smoke.py`
  executam o adaptador incluído e um peer SSE simulado no loopback. O
  teste cobre opt-in, leitura de recibo, deduplicação, slot ocupado,
  encerramento do socket por cancelamento, logout sem fragmentos,
  saída excessiva, recusa de ferramentas e recuperação após reiniciar.
  Os contadores desse ensaio vêm da fixture.
- `cargo test --locked --bin reddington inference::tests` verifica em
  Linux que o supervisor recolhe um processo silencioso no timeout.
- O ensaio de modelo real anterior continua vinculado ao fluxo de
  operador. [Evidência experimental](evidence/continuity-006-offline.json)

[Contrato](profile-inference-contract.md) ·
[Checkpoint RADES](../rades/profile-inference-bridge-state.json)
