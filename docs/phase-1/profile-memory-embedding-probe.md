# Ensaio de embeddings locais para memória privada

O ensaio C52 usou o GGUF oficial Qwen3-Embedding-0.6B-Q8_0, com
llama.cpp b7966 em CPU, uma thread e um slot de 1.024 tokens. O manifesto
registra a revisão dos pesos e do runtime, a origem do tokenizer
incorporado ao GGUF, hashes, pooling do último token, dimensão 1.024,
instrução para consultas e normalização para float32 little-endian.
Os pesos e o binário são insumos do ensaio local.
[Manifesto e resultados](evidence/profile-memory-embedding-probe.json)

## Licenças e isolamento

As fichas da conversão GGUF oficial e do modelo original declaram
Apache-2.0. O pacote do llama.cpp inclui a licença MIT e o aviso de
copyright dos autores do ggml. O ensaio executa os artefatos obtidos
dessas fontes, sem incorporá-los ao repositório. Uma futura distribuição
dos artefatos exigirá preservar os avisos aplicáveis e auditar o pacote
efetivamente distribuído.
[Modelo GGUF fixado](https://huggingface.co/Qwen/Qwen3-Embedding-0.6B-GGUF/tree/370f27d7550e0def9b39c1f16d3fbaa13aa67728) ·
[Modelo original fixado](https://huggingface.co/Qwen/Qwen3-Embedding-0.6B/tree/97b0c614be4d77ee51c0cef4e5f07c00f9eb65b3) ·
[Licença do runtime](https://github.com/ggml-org/llama.cpp/blob/8872ad2125336d209a9911a82101f80095a9831d/LICENSE)

Bubblewrap separou rede e processos. Houve apenas loopback, ambiente
limpo, pesos montados para leitura e ausência do diretório do workspace
na cápsula. O ensaio limita a CPU do processo a 30 segundos e o espaço de
endereçamento a 3 GiB. Esses limites são por processo e o limite de
endereçamento difere de um teto de RAM da árvore de processos. O
supervisor de produção e seus controles continuam sendo um requisito
antes de habilitar perfis. A recusa de um GGUF com hash divergente
foi observada antes da inicialização do servidor.
[Lançador do ensaio](../../tests/local_memory_embedding_probe.sh)

## Comparação com a busca literal

Os dois métodos consultaram o corpus fixado na C51, com três notas
privadas válidas no perfil e uma nota de outro perfil fora dos
candidatos. Os três casos com um item relevante tiveram a seguinte
classificação, estável em três consultas repetidas por caso.

| Consulta | Recall@5 literal | Recall@5 Qwen | nDCG@5 literal | nDCG@5 Qwen |
| --- | ---: | ---: | ---: | ---: |
| Literal | 1 | 1 | 1 | 1 |
| Paráfrase em português | 0 | 1 | 0 | 1 |
| Paráfrase em inglês | 0 | 1 | 0 | 1 |

Na consulta sem nota relevante, o ranking vetorial retornou as três
notas e a busca literal retornou zero. O conjunto pequeno demonstra
o comportamento de ranking e expõe a ausência de abstenção. A qualidade
em corpus reais permanece em aberto. A resposta futura devolve resultados
de similaridade, com opção explícita de busca literal.
[Corpus e avaliação](../../tests/test_memory_semantic_search_contract.py)

## Recursos e interrupção

As 12 consultas curtas tiveram mediana de 40,65 ms e máximo de 373,49 ms.
As repetições usam os mesmos textos e podem aproveitar cache, portanto
o relatório preserva a primeira execução e as repetições por consulta.
O servidor respondeu à prontidão em 1,12 s. Uma consulta de 256 bytes
usou 147 tokens reportados e 1,90 s. A nota de 4.096 bytes com 514 tokens
usou 8,55 s. A segunda nota de 4.096 bytes produziu 2.049 tokens na
tokenização e ficou fora do despacho. A admissão precisa comparar os
tokens produzidos após a formatação com a janela disponível.

O RSS máximo observado para o servidor chegou a 1.411.352 KiB durante
o caso de interrupção. Com o slot em processamento, o supervisor enviou
`SIGTERM` e, após a janela de um segundo, encerrou o grupo com `SIGKILL`.
A conexão foi interrompida sem resultado, o processo terminou em 1,03 s
e um novo processo respondeu a uma consulta. O ensaio comprova
cancelamento por encerramento do processo neste recorte. A produção
precisa explicitar o custo de reinício e os limites da árvore de
processos. As medições vieram de uma única máquina com um slot e não
determinam capacidade sob concorrência.
[Durações, CPU e RSS](evidence/profile-memory-embedding-probe.json)

## Reprodução

Obtenha o arquivo de release e o GGUF pelos links fixados no manifesto.
O lançador usa o executável `bwrap` do host, valida ambos os SHA-256 na
cápsula e produz JSON com tempos, CPU do processo, RSS, contadores quando
informados pelo provedor, ranking e interrupção. Os tempos referem-se ao
binário de release, com entradas sintéticas e um único slot.

```sh
export REDDINGTON_TEST_LLAMA_ARCHIVE=/caminho/llama-b7966-bin-ubuntu-x64.tar.gz
export REDDINGTON_TEST_EMBEDDING_GGUF=/caminho/Qwen3-Embedding-0.6B-Q8_0.gguf
sh tests/local_memory_embedding_probe.sh
```

O próximo lote implementa o índice derivado em SQLite. A integração do
supervisor dedicado precede a API e a ativação da busca semântica.
[Checkpoint RADES](../rades/profile-memory-embedding-probe-state.json)
