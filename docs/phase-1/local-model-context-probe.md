# Fronteira de contexto do modelo local

O ensaio mediu llama.cpp b7966 com SmolLM2-135M-Instruct-Q4_K_M
fixado por SHA-256, em CPU, com uma thread, um slot de 768 tokens
e apenas loopback. O objetivo foi medir a reserva de 96 tokens
solicitada pelo adaptador local, usando texto sintético na API do
modelo.

## Método

`/props` informou 768 tokens por slot e forneceu o template de chat.
Para cada entrada, `/apply-template` compôs a mensagem e `/tokenize`
contou os tokens com `parse_special=true` e `add_special=true`. A execução
de calibração reportou 41 tokens de entrada, iguais à contagem
renderizada. A mesma renderização sem interpretar tokens especiais
produziu 70. O relatório vincula os resultados ao SHA-256 do template.

A matriz usou seis entradas com tamanhos exatos em tokens renderizados.
Todas tinham entre 1.338 e 1.534 bytes de conteúdo. Foram solicitados
96 tokens de saída pelo endpoint de chat com SSE, cache desligado,
temperatura zero e um viés sintético para um token de texto. Esse
controle evitou que o fim natural da sequência ocultasse o teto de
saída. Cada execução registrou status HTTP, contadores do provedor,
encerramento do stream e ocorrências de deslocamento nos logs do peer.

## Resultados

| Entrada renderizada | Configuração padrão e `--no-context-shift` | `--context-shift` |
|---:|---|---|
| 671 | HTTP 200, 96 tokens de saída | HTTP 200, 96 tokens de saída |
| 672 | HTTP 200, 96 tokens de saída | HTTP 200, 96 tokens de saída |
| 673 | HTTP 200, 95 tokens de saída | HTTP 200, 96 tokens de saída e um deslocamento |
| 767 | HTTP 200, 1 token de saída | HTTP 200, 96 tokens de saída e um deslocamento |
| 768 | HTTP 400, `exceed_context_size_error` | HTTP 400, `exceed_context_size_error` |
| 769 | HTTP 400, `exceed_context_size_error` | HTTP 400, `exceed_context_size_error` |

Em todas as respostas HTTP 200, o contador de entrada coincidiu com
a contagem do template e o servidor encerrou o SSE com `[DONE]` e
razão `length`. As reduções de 96 para 95 ou 1 na configuração
padrão e em `--no-context-shift` ocorreram na saída. Com deslocamento,
o servidor produziu a saída completa usando a janela móvel em 673
e 767 tokens. O relatório permite distinguir os cortes de saída,
os deslocamentos de contexto e as recusas de entrada.

## Consequência para a admissão

Neste par de binário e pesos, com 768 tokens por slot e reserva de 96,
a fronteira medida para preservar a reserva integral foi **672 tokens
de entrada após o template**. HTTP 200 e `finish_reason=length` isolados
são insuficientes para validar essa reserva. A admissão futura precisa
verificar `tokens_renderizados + reserva <= contexto_por_slot` antes
de abrir a geração. O teto de 4.096 bytes do adaptador é uma verificação
independente.

O próximo lote conecta a contagem à configuração de modelo habilitada
pelo operador, compara a capacidade e o template observados com o
perfil conhecido do peer e exercita a recusa antes de
`/v1/chat/completions`. As rotas atuais continuam oferecendo prompts
de texto simples. A admissão de memória e skill requer validação de
suas mensagens compostas.

## Reprodução

Use o arquivo compactado e o GGUF fixados no
[relatório experimental](evidence/local-model-context-probe.json).

```sh
export REDDINGTON_TEST_LLAMA_ARCHIVE=/caminho/llama.tar.gz
export REDDINGTON_TEST_GGUF=/caminho/model.gguf
bwrap --unshare-net --die-with-parent --bind / / --dev-bind /dev /dev --proc /proc \
  python3 tests/local_model_context_probe.py
```

[Checkpoint RADES](../rades/local-model-context-probe-state.json)
