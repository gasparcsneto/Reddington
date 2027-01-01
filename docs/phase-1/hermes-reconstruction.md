# Reconstrução governada do bundle Hermes

Este lote parte do [PR #393](https://github.com/gasparcsneto/Reddington/pull/393) e da [autorização de reconstrução](https://github.com/gasparcsneto/Reddington/pull/393#issuecomment-8288124335). O procedimento produz um **candidato não aprovado** em diretório privado. O checkpoint operacional permanece em 148/150.

## Insumos e transformações

- O [lock de fontes](evidence/hermes-bundle-sources.lock.json) fixa os 95 insumos públicos do relatório de revisão, incluindo 91 wheels. O instalador PyPA 0.7.0 é um insumo de build separado e fixado por SHA-256. O wheel contém sua licença MIT. O instalador lê hashes do RECORD, instala offline e não executa código das wheels.
- A extração resolve links internos para bytes regulares e recusa entradas inesperadas, duplicadas ou fora da raiz. Preserva os bytes públicos de Hermes e CPython. A configuração do venv é gerada para `/run/rddq-bundle`. O marcador local de build, o marcador de gestão externa e a alteração anterior de `_sysconfigdata` ficam fora da receita. Os bytes de configuração da release são preservados, e as diferenças da composição anterior exigem novos digests.
- A instalação regenerou os RECORDs e conferiu os 12 scripts auxiliares de `pypng` e o manual de `qrcode` nos seus destinos. Para os scripts, a comparação inclui a troca do shebang pelo executável do venv. O [lock de avisos](evidence/hermes-rebuild-notices.lock.json) recupera os dois textos MIT de `pypng` e `firecrawl-anydoc`, as duas fichas de atribuição do GGUF e o texto Apache-2.0. A declaração Apache-2.0 do GGUF inclui atribuição a bartowski pela quantização. A ficha do modelo base fornece atribuição, com a revisão exata usada para a quantização ainda sem confirmação.
- `fetch-use 0.4.0` declara MIT, mas a wheel e o sdist não trazem aviso identificável. O repositório indicado retornou 404. Os sete sdists publicados entre 0.1.0 e 0.4.0 foram verificados pelos digests do PyPI e não apresentaram arquivo de licença ou aviso de copyright identificado pela busca textual. O `browser-harness 0.1.13` depende de `fetch-use`. Uma composição reduzida exigiria revisão própria da cadeia de dependências e do comportamento ACP. Para `firecrawl-anydoc`, [36 crates foram identificados no ELF](evidence/hermes-firecrawl-observed-licenses.json) e seus avisos públicos conferidos. Isso deixa abertos o conjunto completo de vínculos nativos e as obrigações aplicáveis ao artefato. As bibliotecas do host e a resolução do loader também dependem da qualificação do runner.

Para repetir a construção em ambiente autorizado:

```sh
umask 077
base=$(mktemp -d)
python3 -B -m rades.hermes_rebuild --download --cache "$base/cache" --output "$base/first"
python3 -B -m rades.hermes_rebuild --cache "$base/cache" --output "$base/second"
cmp "$base/first/evidence.json" "$base/second/evidence.json"
```

A CI [de reconstrução](../../.github/workflows/hermes-reconstruction.yml) repete o download e a construção em dois runners Ubuntu hospedados. Compara manifesto, arquivo compactado, totais e versão do compressor. O download HTTPS permite até duas retentativas transitórias e mantém a validação de tamanho e digest antes de usar qualquer insumo. Somente a atestação sanitizada atravessa jobs. O manifesto integral, o tar.zst, o SBOM e os detalhes da varredura permanecem no diretório privado descartado ao encerrar o job.

As duas reconstruções locais, com diretórios novos e os mesmos insumos públicos conferidos, produziram exatamente **41.014 arquivos**, **899.836.211 bytes expandidos**, manifesto `c8cee8b8722e4a96ca4f77f3feb2fbd309afc9ab2a29a187ddd5a12a75c689cc` e tar.zst `138e79e53d2c7b00e6c87faff9f4e08718dc067d032bdad9b6a664a5776f1c77` com Zstandard 1.5.7. A comparação com o manifesto anterior confirmou 40.786 arquivos de bytes idênticos, 184 alterações em caminhos comuns, 44 caminhos novos e 93 retirados. O verificador de produção conferiu a árvore em montagem somente leitura. Os digests do runner podem diferir quando muda a versão do compressor. O digest de cada futura execução precisa corresponder à sua própria aprovação.

O scanner procurou cabeçalhos de chaves privadas, formatos de token e nomes sensíveis. Identificou 122 arquivos distintos, 117 de componentes públicos com bytes preservados e 5 com hashes que coincidem com payloads das wheels fixadas. A coincidência com bytes públicos orienta a triagem. A revisão independente ainda precisa avaliar as ocorrências e validar os avisos. A saída pública divulga apenas os totais.

O SBOM privado usa CycloneDX 1.6 e vincula os 95 insumos verificados ao manifesto e ao arquivo compactado. Registra as dependências e licenças declaradas pelas wheels com os marcadores originais. A composição é marcada como incompleta enquanto faltarem a identificação dos vínculos nativos e a confirmação das dependências do host.

## Aprovação e execução real

1. Obter do titular o aviso correspondente aos bytes de `fetch-use 0.4.0` e fechar a atribuição nativa registrada no lock. Atualizar os pins e comparar duas novas reconstruções do SHA candidato. Usar a evidência sanitizada de ambos os jobs para a decisão.
2. Na fase de execução, configurar o Environment GitHub `rades-hermes-approved` com o proprietário como revisor obrigatório e **Prevent self-review** ativo. Use apenas a branch confiável `test/rades-hermes-qualification`. Uma identidade autorizada distinta do proprietário inicia o run. A aprovação descreve literalmente o SHA, run, tentativa, digest do manifesto e do tar.zst no formato de `rades.hermes_approval.review_comment`. O verificador consulta o histórico autenticado do GitHub, aplica essas vinculações e recusa aviso pendente, autorrevisão e digests divergentes.
3. Depois da aprovação, o job de qualificação deve reconstruir com o mesmo SHA, confirmar os dois digests e montar o resultado somente para leitura em `/run/rddq-bundle`. Isso evita transferir arquivos. O procedimento `scripts/rades/qualify-hosted-hermes.sh` continua sendo a porta de execução e exige cgroup v2 delegado, 1 CPU, 2 GiB, zero swap, 64 PIDs e scratch isolado. A evidência de turno real, cancelamento com texto ativo, encerramento da árvore, recuperação e limpeza deve escapar do job somente na forma sanitizada.

O workflow disponível executa a reconstrução e a comparação. O [workflow protegido de qualificação](../../.github/workflows/hermes-qualification.yml) foi preparado para a branch de execução. Ele recusa a medição enquanto houver pendências no lock. Depois da revisão no Environment ele reconstrói o mesmo candidato, compara a evidência com a medição anterior, valida a aprovação pelo GitHub e só então chama o procedimento de execução. O passo de limpeza remove a árvore privada e encerra eventual unidade restante. A branch de execução não foi ativada. Nenhum runtime do candidato foi usado nos testes deste lote.
