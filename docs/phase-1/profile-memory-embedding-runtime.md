# Supervisor local de embeddings

A Continuidade 054 conecta o índice SQLite a uma cápsula Bubblewrap para
llama.cpp b7966 e Qwen3-Embedding-0.6B-Q8_0. O operador fornece os dois
artefatos por caminhos absolutos e seleciona os perfis habilitados.
Habilitar um perfil executa uma consulta sintética de verificação antes
de gravar o opt-in. Pesos e runtime permanecem insumos externos.
[Supervisor Rust](../../src/memory_embedding_runtime.rs) ·
[Manifesto](../../integrations/memory_embedding_model.json)

Cada execução verifica o pacote e o binário do llama.cpp. Os pesos são
copiados para um arquivo anônimo selado antes de iniciar o servidor. A
cópia precisa coincidir com o SHA-256 do manifesto e o servidor só recebe
acesso à cópia. A cápsula separa rede, processos e montagens, com apenas
loopback, sem workspace e com os insumos montados para leitura. O
supervisor limita entrada e saída, descarta os logs do provedor e devolve
categorias de erro fixas.
[Cápsula](../../integrations/memory_embedding.py)

## Admissão e encerramento

O manifesto v2 fixa o pré-processamento. O supervisor mede a entrada após
o prefixo da consulta e envia os próprios IDs de tokens ao provedor. O
tokenizador trata o texto como literal, inclui os tokens de sequência e
recusa mais de 1.024 tokens antes de solicitar o vetor. O resultado precisa
ter exatamente 1.024 componentes finitos e uma contagem de entrada
consistente com a tokenização. O fingerprint v2 se distingue do manifesto
do ensaio C52 que enviava texto. O índice compara o fingerprint e a
dimensão antes de reservar o trabalho.

Uma instância do supervisor tem uma vaga de cálculo. O processo utiliza
uma thread, sem GPU. Os prazos totais da cápsula são cinco segundos para
consulta e vinte para indexação. O ambiente limita CPU a 24 segundos e
espaço de endereçamento a 3 GiB por processo. Esses limites não
estabelecem uma cota agregada de RAM ou CPU entre processos e servidores.
O executor deste ensaio não ofereceu cgroup delegado gravável.

Ao abandonar uma consulta ou atingir o prazo, o supervisor encerra e
recolhe o lançador antes de liberar a vaga. O namespace de processos
contém o servidor iniciado pela cápsula. Cancelar indexação antes de
publicar deixa a reserva expirar para retomada pelo SQLite. Uma falha
transitória reportada ao store aplica a política de retentativas. Ao
editar uma nota durante um cálculo, o resultado deixa de ter uma revisão
válida e é rejeitado no commit.

## Validação e próxima etapa

Testes locais cobrem resposta fora do contrato, limite de saída,
timeout e cancelamento. O ensaio com o Qwen real verifica opt-in,
recusa de pesos divergentes, recusa prévia de uma nota que excede a
janela, indexação, descarte após edição concorrente e consulta após
cancelamento. A rota semântica ainda depende de validar a sessão do
próprio perfil antes e depois do cálculo e de servir apenas os metadados
do índice. O supervisor permanece na biblioteca até essa integração.
[Evidência](evidence/profile-memory-embedding-runtime.json) ·
[Checkpoint RADES](../rades/profile-memory-embedding-runtime-state.json)

Na execução registrada, habilitar levou 2,52 s, indexar uma nota curta
levou 2,25 s e consultar levou 3,56 s. A consulta após cancelar na fase de
inicialização levou 2,20 s. O provedor reportou 29 tokens para a consulta
em português. Cada chamada inclui validação do pacote, cópia selada e
inicialização do modelo. Os valores são amostras de um executor, com
build Rust de teste e o binário llama.cpp distribuído como release.

Para repetir o ensaio, use os artefatos fixados no relatório C52 e
execute em Linux com suporte a Bubblewrap.
[Artefatos](evidence/profile-memory-embedding-probe.json)

```sh
export REDDINGTON_TEST_LLAMA_ARCHIVE=/caminho/llama-b7966-bin-ubuntu-x64.tar.gz
export REDDINGTON_TEST_EMBEDDING_GGUF=/caminho/Qwen3-Embedding-0.6B-Q8_0.gguf
cargo test --locked --test local_memory_embedding_runtime -- --ignored --nocapture
```
