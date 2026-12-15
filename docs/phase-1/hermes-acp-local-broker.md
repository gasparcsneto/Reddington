# Broker local de texto do Hermes ACP

O broker usa um socket Unix de entrada e um socket de backend em outro
diretório privado. O operador inicia uma instância por tentativa.
`GET /v1/models` devolve o alias fixado sem contatar o backend.
`POST /v1/chat/completions` aceita uma mensagem de usuário e uma
mensagem de sistema opcional. A política recusa ferramentas, multimídia,
parâmetros de geração escolhidos pelo cliente e outros endpoints.
Uma requisição de chat bem enquadrada consome a admissão da instância,
inclusive quando a política ou o preflight a recusa.
[Implementação](../../integrations/acp_broker.py)

O broker verifica build, modelo, template e contexto efetivo por slot
na conexão ao llama.cpp. Renderiza e tokeniza a conversa inteira antes
de abrir a geração nessa mesma conexão. Reserva 96 tokens para a saída,
solicita uso no stream e projeta apenas texto para o consumidor.
Expiração, falha de transporte, tool delta ou contador inconsistente
encerram a tentativa. O consumidor pode receber texto provisório antes
de uma falha. Somente o recebimento de um final válido e de `[DONE]`
permite emitir a confirmação. Sem métricas no stream válido, o recibo
registra uso nulo. Nenhuma geração é reenviada.

O executável recebe uma política JSON compacta com os campos
`version`, `model_alias`, `build_info`, `template_sha256` e
`context_tokens`. O comando local recebe caminhos absolutos com
diretórios distintos, privados e do mesmo usuário.

```sh
python3 -m integrations.acp_broker \
  --listen /absolute/private/front/attempt.sock \
  --backend /absolute/private/model/llama.sock \
  --policy /absolute/policy.json
```

O subprocesso publica um recibo JSON sanitizado em stdout, encerra após
o turno e remove seu socket de entrada. O supervisor futuro deve
validar os artefatos realmente montados, criar os namespaces do Hermes,
relay e backend, controlar a árvore com cgroup e confirmar a limpeza
antes de devolver capacidade. O campo de build do peer faz parte do
preflight e pressupõe o executável pinado pelo supervisor. O broker
é um componente independente do CLI ACP e do Studio neste incremento.
[Contrato de supervisão](hermes-acp-local-boundary.md)

## Validação reproduzível

`python3 -m unittest discover -s tests -p 'test_acp_broker.py' -v`
cria sockets Unix locais com fixtures. Os casos verificam a borda
4.000/4.001 tokens com reserva de 96, continuidade da conexão, geração
única, limites de frames e saída, falha de preflight, uso repetido ou
inválido, ausência limpa de uso e timeout sem retry.

O ensaio opcional gera texto pelo broker com o binário e o GGUF
fixados. O backend segue isolado em Bubblewrap e a entrada é sintética.

```sh
REDDINGTON_TEST_LLAMA_ARCHIVE=/path/to/llama-b7966.tar.gz \
REDDINGTON_TEST_GGUF=/path/to/SmolLM2-135M-Instruct-Q4_K_M.gguf \
python3 tests/acp_broker_real_probe.py
```

[Evidência do modelo real](evidence/hermes-acp-broker-real.json)

O RADES passou a paginar os PRs abertos ao autenticar o handoff, pois a
fila de PRs chegou ao limite anterior de 30. O próximo lote conecta o
broker ao supervisor local Hermes e trata cancelamento e recuperação
da capacidade no ciclo completo da cápsula.
[Checkpoint](../rades/hermes-acp-local-broker-state.json)
