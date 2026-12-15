# 0012 · Busca semântica local sobre notas vigentes

**Estado** · Proposto para a Fase 1.

Até 32 notas por perfil permitem classificar exatamente as representações
vigentes com uma passagem linear sobre o SQLite. O índice por revisão e
geração fica na fronteira de autorização da nota. A publicação revalida
esses vínculos depois de produzir o vetor em um processo local. A resposta
serve metadados, e o valor continua disponível pelo GET autorizado.

FTS5 acrescentaria busca lexical tokenizada e relevância, com regras de
retenção para um índice textual separado. Um índice aproximado em serviço
externo aumentaria o estado operacional e exigiria sincronizar autorização,
vencimento e restauração fora do SQLite. A escala atual favorece a passagem
exata. O contrato preserva a busca literal como linha de base e adia um
índice aproximado até haver demanda e medições comparáveis.

A ponte de geração local comprovou uso em loopback. Um runtime de embeddings
precisa de qualificação própria. O probe pode comparar o modo embeddings do
llama.cpp e um runtime dedicado, considerando licença, modelo, pooling,
dimensão, custo de processo e isolamento. O fingerprint fixa o artefato e
o pré-processamento. O backup gerenciado exclui o índice derivado e a
restauração reconstrói somente notas vigentes sob configuração autorizada.
[Contrato e ensaio](../phase-1/profile-memory-semantic-search.md)

O ensaio C52 usou Qwen3-Embedding-0.6B-Q8_0 e pooling do último token
como referência experimental. A integração do supervisor, a admissão
por tokens e as medições em corpus representativo permanecem separadas
da construção do índice SQLite.
[Qualificação e evidência](../phase-1/profile-memory-embedding-probe.md)

O schema v14 usa uma linha de trabalho por nota, que guarda o vetor após
publicação. A revisão rotaciona em cada edição e elimina essa linha.
A geração separa ativações do mesmo modelo. Cópias gerenciadas descartam
a configuração junto com as linhas derivadas para exigir nova habilitação
no executor restaurado.
[Implementação no SQLite](../phase-1/profile-memory-semantic-store.md)

O supervisor C54 executa uma cápsula por requisição, verifica os pesos
em uma cópia selada e usa tokens validados como entrada da inferência.
O manifesto v2 fixa essa entrada para delimitar a geração do índice.
As medições de cache e limites agregados permanecem decisões de
implantação. A integração HTTP exige revalidação da sessão após o
cálculo.
[Supervisor do modelo local](../phase-1/profile-memory-embedding-runtime.md)

A rota C55 exige a sessão do próprio perfil e descarta o resultado
quando a sessão ou a geração muda. A busca retorna uma página de
metadados, com erros distintos para indisponibilidade, concorrência e
prazo. A ativação e a remoção das permissões vêm da configuração local
do operador.
[API de busca privada](../phase-1/profile-memory-semantic-api.md)
