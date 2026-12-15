# Verificação do orçamento de contexto

A ponte verifica o contexto antes de abrir a geração quando o operador
configura `REDDINGTON_MODEL_CONTEXT_POLICY`. A política usa um arquivo
JSON regular de até 4 KiB. Com essa configuração, o servidor executa
a cópia do adaptador Python incluída no binário.

Exemplo para llama.cpp b7966, SmolLM2 fixado, um slot em `-c 768` e
`--alias smollm2-guard`:

```json
{
  "model_alias": "smollm2-guard",
  "build_info": "b7966-8872ad212",
  "context_tokens": 768,
  "template_sha256": "872be49dbb638044ad01b60388f48d469ff2980e5f0dccdc22ec907db54d0788"
}
```

`REDDINGTON_LLAMA_PORT` seleciona a porta em loopback e
`REDDINGTON_MODEL_PROFILES` concede a rota aos perfis cadastrados.
Quando o catálogo de modelos mostra `context_preflight: true`, a
verificação acontece em cada despacho. O caminho de configuração que
usa `REDDINGTON_MODEL_BRIDGE` sem política continua disponível.

Na mesma conexão HTTP, a ponte valida `/props`, confirma alias, build,
slot, contexto e hash do template, renderiza a mensagem com
`/apply-template` e conta seus tokens com `/tokenize`. A mesma mensagem
é enviada para `/v1/chat/completions` se
`tokens_renderizados + 96 <= contexto_por_slot`. O teto de 4.096 bytes
continua aplicado separadamente. A configuração pressupõe um servidor
local sob controle do operador, com pesos fixados no ambiente.

Uma entrada grande demais termina a tentativa com `context_limit`.
Metadados divergentes, contagem inválida ou encerramento da conexão
durante a verificação terminam com `context_unverified`. Em ambos os
casos, a geração fica bloqueada. A rota do perfil pode já ter aberto
o stream para anunciar o recibo durável e devolver o erro terminal.
Se o provedor informar depois uma contagem incompatível, a ponte
recusa a confirmação do resultado. A integração de memória e skill
aplica a mesma verificação à mensagem composta.
[Anexos na inferência por perfil](profile-inference-context-attachments.md)

## Evidência reproduzível

Após `cargo build --locked`:

- `python3 tests/local_model_context_guard_smoke.py` usa um peer HTTP
  local simulado para verificar a mesma conexão, as divergências de
  configuração, a contagem indisponível, o limite de 672/673 tokens e
  a ausência de chamadas de geração para as recusas de admissão.
- Para o ensaio real, aponte `REDDINGTON_TEST_LLAMA_ARCHIVE` e
  `REDDINGTON_TEST_GGUF` para os artefatos fixados e execute
  `python3 tests/local_model_context_guard_smoke.py --real` dentro de
  um namespace de rede com somente loopback, como no
  [ensaio da fronteira](local-model-context-probe.md). A rota autenticada
  aceitou 672 tokens e recusou 673. O log do peer registrou uma única
  chamada a `/v1/chat/completions`. A resposta da primeira entrada
  reportou 672 tokens de prompt e 1 token de saída.

[Relatório experimental](evidence/local-model-context-guard.json) ·
[Checkpoint RADES](../rades/local-model-context-guard-state.json)
