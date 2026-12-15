# Busca semântica local de notas por perfil

**Estado** · Contrato proposto C51 sobre `da998b7bb1eae68d21434729157148b0d6d67c62`.
Nesse SHA, a busca textual filtra o perfil, a vigência e a chave no SQLite.
Cada perfil admite 32 notas de até 4.096 bytes. A revisão opaca muda com
cada gravação e identifica o valor elegível para indexação. O contrato
propõe um índice derivado para a memória privada por perfil.
[Busca textual](profile-memory-text-search-store.md) · [Revisões das notas](profile-memory-sharing-store.md)

## Autorização e consulta

O ambiente habilita a indexação explicitamente para perfis configurados,
usando um provedor local qualificado. A primeira rota proposta,
`POST /api/memory-semantic-search/{profile}`, exige um login de perfil no
próprio escopo. A decisão antecede o acesso ao índice e ao provedor.
Operador, perfis diferentes e modo legado recebem `403`. Ausência de
sessão válida no ingresso recebe `401`. O servidor confere a sessão antes
de obter o embedding e reaplica a autorização na leitura dos resultados.
Uma sessão substituída ou encerrada durante o cálculo fica sem resposta
de dados. A leitura final usa um snapshot com perfil, geração e revisão
vigentes e `expires_ms IS NULL OR expires_ms > now_ms`.

O corpo JSON tem até 4 KiB. `query` contém de 1 a 256 bytes UTF-8, sem NUL,
com pelo menos um caractere fora dos espaços ASCII. `limit` é inteiro de
1 a 16 com padrão 10. O perfil e o modelo de embeddings são determinados
pelo servidor. A resposta `Cache-Control: no-store` inclui `key`,
`updated_ms`, prazo quando houver e estado `ready` ou `indexing`.
`indexing` informa que há nota vigente sem representação elegível para
essa geração. A cobertura divulgada à interface se limita a esse estado.
Configuração indisponível, saturação e erro de validação têm respostas
distintas com mensagens fixas. O cliente pode fazer uma busca textual
explícita enquanto o modelo semântico estiver indisponível.

O conjunto consultado contém valores vigentes do próprio perfil. Memória
compartilhada, turnos, skills, recibos e histórico ficam fora desse índice.
Assim como na busca textual, o cliente abre uma nota por leitura direta
autorizada. A resposta semântica devolve até uma página ordenada por
similaridade cosseno decrescente e chave binária crescente nos empates.
Vetores, escores, teor de notas e consulta ficam fora da resposta, dos
logs e das métricas. Escores não representam confiança na resposta.

## Provedor local e identificação do modelo

O supervisor envia ao processo verificado somente o texto de uma nota ou
consulta, com finalidade `document` ou `query`. O processo qualificado
opera sem rede externa, sem credenciais de integração e com leitura
limitada aos artefatos locais fixados. A fronteira de execução precisa
comprovar isolamento, encerramento do filho e limites antes de indexar
notas reais. O caminho de geração textual existente demonstra streaming
local. A interface de embeddings, o pooling e seu consumo ainda exigem
qualificação própria.

A identidade do modelo é SHA-256 de manifesto canônico versionado.
Ele identifica arquivos de pesos e tokenizer por hash, runtime por hash
ou build reproduzível, pooling, prefixos por finalidade, dimensão e
formato de normalização. Mudar qualquer parâmetro invalida o índice
existente. O modelo e suas dependências exigem origem, versão, licenças e
avisos em separado. A configuração admite uma dimensão de 1 a 1.024.
A representação é `float32` normalizado em little-endian. O store rejeita
quantidade diferente da dimensão registrada, valores não finitos ou
norma nula. A similaridade acumula em `float64` em ordem fixa. Consultas
recebem o mesmo pré-processamento e permanecem em memória até a resposta.

## Revisão, retenção e recuperação

Uma representação associa perfil, chave, revisão, fingerprint e geração
do índice. A geração muda ao desabilitar, trocar ou reconstruir a
configuração, mesmo se o fingerprint for reutilizado. O trabalhador
reserva um trabalho deduplicado para essa tupla, captura o texto e libera
o SQLite antes de chamar o provedor. O commit compara novamente a revisão,
a configuração e a vigência. Retorno atrasado após edição, exclusão,
expiração, desativação ou troca de modelo é descartado. A autorização de
consulta também exige a tupla atual, mesmo se a coleta estiver parada.

A edição e a exclusão invalidam os derivados na transação do store.
A política para expiração reutiliza a fronteira inclusiva da nota e a
coleta em lotes. Mudança de configuração e desligamento reaproveitam o
mesmo caminho de descarte. A recuperação revisita trabalhos abandonados
com fencing e limites de tentativas. Falhas transitórias podem receber
até três tentativas com backoff e contador por geração e revisão. Erro
de licença, invalidação de modelo ou indisponibilidade do isolamento
desabilitam o caminho semântico até a correção. A consulta textual tem
contrato e operação independentes.

O backup gerenciado publica uma cópia sem vetores e sem trabalhos ativos
de indexação. A cópia deve ser compactada após a remoção dos derivados
e verificada antes da publicação. Restaurar gera novo índice a partir de
notas ainda vigentes e da configuração local validada. A política do
arquivo ativo, WAL e backups anteriores segue a retenção do host. A
remoção lógica de um vetor da leitura não garante apagamento físico.

## Limites e ensaios comparáveis

O recorte inicial propõe um slot de embeddings por instalação, um máximo
de 32 candidatos por perfil e uma representação por nota vigente. Até
1.024 componentes produzem até 128 KiB de vetores brutos por perfil, além
de metadados e overhead do SQLite. Os orçamentos iniciais a medir são
5 segundos para consulta e 20 para indexação por nota. O supervisor
registra duração, categoria do resultado e ocupação do slot. Na primeira
qualificação, medir conjuntos frios e aquecidos, reuso de processo,
memória, CPU, tempo de geração, tamanho de índice e comportamento após
cancelamento. Medições devem distinguir debug e release.

O corpus sintético de referência contém consultas literais e paráfrases
em português e inglês, distratores e uma nota vizinha com escore alto.
Os dois métodos usam as mesmas notas vigentes, o mesmo escopo, as mesmas
relevâncias pré-rotuladas e o mesmo `k`. O ensaio de referência compara a
SQL literal atual e vetores escolhidos manualmente para provar a ordenação
e as métricas. A próxima etapa troca apenas o gerador de vetores pelo
modelo e repete a comparação. Reportar por consulta o recall e nDCG no
top 5, agrupados por literal, paráfrase e sem correspondência. Nos casos
sem relevante, publicar se houve retorno e seus itens separadamente.
Qualidade de modelo e metas de latência dependem dessa medição real.

| Etapa | Aceitação |
| --- | --- |
| Provedor | Validar licença, hashes e dimensionamento. Verificar saída finita, pooling e pré-processamento. Medir qualidade e custo no corpus fixo, encerramento e limites em executor isolado. |
| Store | Testar publicação concorrente, mudança de revisão ou geração, visibilidade no prazo exato, purga, recuperação e cópias gerenciadas sem representações. |
| API | Verificar escopo antes do provedor e após o cálculo, saturação, timeouts, estados de cobertura, resposta de metadados e privacidade em loopback. |
| Studio | Oferecer escolha explícita entre busca textual e semântica, abrir uma nota depois da seleção e verificar teclado, viewport móvel e resultados obsoletos. |

[Ensaio de referência](../../tests/test_memory_semantic_search_contract.py) ·
[Evidência](evidence/profile-memory-semantic-search-contract.json) ·
[ADR](../decisions/0012-profile-memory-semantic-search.md)
