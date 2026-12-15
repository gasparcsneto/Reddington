# Hermes ACP com inferência local

O supervisor ACP do Reddington negociou a versão 1 com Hermes v1.0.3
(`0d1146454c1f98757ec420f14ab480c29dc8367e`), abriu uma sessão e recebeu
eventos de texto e o estado final do turno. O ensaio usa o servidor llama.cpp
b7966 e o GGUF SmolLM2-135M da Continuidade 006, com 4.096 tokens de contexto,
até 96 de saída, um slot e uma thread de CPU. O artefato fixa os hashes dos
três arquivos de entrada.
[Resultado](evidence/hermes-acp-local-text.json)

| Rota Hermes | Resultado do ensaio real |
| --- | --- |
| `custom` com 4.096 tokens | Negociou ACP v1 e abriu sessão. A checagem de contexto do Hermes rejeitou o prompt antes de qualquer POST de geração, aplicando o mínimo de 64.000 tokens. |
| `lmstudio` com contexto explícito de 4.096 tokens | A exceção do Hermes para esse adaptador aceitou o contexto real. O endpoint foi o servidor compatível llama.cpp em loopback. A tarefa aritmética chegou em vários eventos e terminou com `end_turn`. O segundo prompt recebeu `session/cancel` após o primeiro texto e terminou com `cancelled`. |

O teste inspeciona as requisições que chegaram ao servidor real. As duas
gerações pediram streaming, sem schemas de ferramentas. A configuração
desativa os toolsets ACP e local, MCP e a inferência auxiliar para gerar
títulos. O cliente falha se receber chamada de ferramenta ou pedido de
permissão durante o turno. O namespace oferece apenas a interface loopback,
sem acesso ao host. Um perfil novo recebe apenas os arquivos produzidos pelo
ensaio e o subprocesso Hermes recebe `HOME` e `HERMES_HOME` desse perfil.

Os contadores do primeiro turno vêm da resposta final ACP. O cancelamento
voltou com os mesmos contadores do turno anterior no piloto. O ensaio
preserva os números brutos para diagnóstico e classifica a medição do turno
cancelado como indisponível. O estado `cancelled` confirma a resposta ACP.
Medir o trabalho que o backend executou antes de liberar o slot continua
pendente. Recuperação após reiniciar o processo foi exercitada na Continuidade
005 em um ensaio separado.
[Evidência anterior](evidence/continuity-005-acp.json)

## Reprodução

Use Linux com Bubblewrap e namespaces de usuário e rede disponíveis, Python
do sistema para o supervisor e um venv dedicado para o Hermes. O ensaio usou
CPython 3.14.10, `agent-client-protocol` 0.9.0 e OpenAI Python 2.54.0 no venv.
O manifesto e o lock do upstream fixam as dependências para preparar esse
ambiente com o extra ACP. Separe a preparação das dependências e dos
arquivos públicos da execução offline do teste.
[Manifesto Hermes](https://github.com/NousResearch/hermes-agent/blob/0d1146454c1f98757ec420f14ab480c29dc8367e/pyproject.toml) ·
[Lock Hermes](https://github.com/NousResearch/hermes-agent/blob/0d1146454c1f98757ec420f14ab480c29dc8367e/uv.lock)

```sh
REDDINGTON_TEST_HERMES_ARCHIVE=/path/to/hermes.tar.gz \
REDDINGTON_TEST_HERMES_VENV=/path/to/hermes-venv \
REDDINGTON_TEST_LLAMA_ARCHIVE=/path/to/llama-b7966.tar.gz \
REDDINGTON_TEST_GGUF=/path/to/SmolLM2-135M-Instruct-Q4_K_M.gguf \
python3 tests/hermes_acp_local_probe.py
```

O teste usa entradas sintéticas e apaga os perfis e logs temporários ao
terminar. O log verboso do llama.cpp contém os prompts sintéticos e o
relatório exporta apenas a forma das requisições, o resultado ACP e os
contadores. Execute o teste com os arquivos fixados e um venv dedicado,
pois o runtime e o venv são legíveis pelo processo isolado.
[Snapshot Hermes](https://codeload.github.com/NousResearch/hermes-agent/tar.gz/0d1146454c1f98757ec420f14ab480c29dc8367e) ·
[llama.cpp b7966](https://github.com/ggml-org/llama.cpp/releases/tag/b7966) ·
[Pesos GGUF](https://huggingface.co/bartowski/SmolLM2-135M-Instruct-GGUF/tree/09816acd5d99df7be770d85ea30822623dab342c)

## Próximo incremento

O RADES seleciona `F1-ACP-LOCAL-BOUNDARY` para formalizar uma rota operacional
baseada em manifesto fixado, tempo e espaço delimitados e autoridade de
texto. Os critérios incluem inspeção da janela efetiva, validade das métricas
por turno, ausência de queda para provedores externos e liberação do slot
após cancelamento. O ensaio atual valida o adapter do operador no laboratório.
