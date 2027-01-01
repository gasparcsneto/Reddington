# Revisão estática do candidato Hermes

**Decisão de engenharia: reter o candidato.** Esta revisão cobre os bytes disponíveis no Codex Cloud e usa como base operacional o PR #164. A qualificação real no GitHub Actions segue condicionada à aprovação do digest por canal independente, à entrega privada autorizada e ao preflight do executor. O estado do RADES permanece em 148/150. [Solicitação de revisão](https://github.com/gasparcsneto/Reddington/pull/164#issuecomment-8036215594) · [Checkpoint](../rades/distributed-postgres-multihost-experiment-spec-state.json)

| Objeto | Bytes | SHA-256 |
| --- | ---: | --- |
| Manifesto v1 | 5.043.385 | `5cdc56dcb661ed6489eb5eba1083fe5227debb95ba6b88932735a7d96bcb7305` |
| Arquivo tar.zst | 373.553.807 | `9d33d91da8b6e5af6742cc7022220fc8a97c44f19b2caf29cf02a12231cb5a9a` |
| Carga regular expandida | 899.718.123 | 41.063 hashes individuais conferidos |

A leitura em fluxo do arquivo confirmou o manifesto interno, comparou os membros regulares ao inventário e rejeitou links, entradas inesperadas, caminhos incompatíveis, duplicatas e bits perigosos nos arquivos. O inventário expandido foi conferido em separado. A evidência publica a distribuição dos tamanhos e as declarações de licença por distribuição Python. O inventário completo e os resultados individuais da varredura ficam no ambiente de revisão. [Evidência sanitizada](evidence/hermes-bundle-review.json)

## Origem e licenças

| Componente | Verificação | Pendência |
| --- | --- | --- |
| Hermes | O manifesto declara `0d1146454c1f98757ec420f14ab480c29dc8367e`, e a licença MIT da raiz está presente. | 31.208 arquivos coincidem com a árvore pública fixada. Os 45 arquivos restantes coincidem após normalização de CRLF para LF feita só na comparação. Revisar ainda os avisos de terceiros e a completude da distribuição. |
| CPython | Versão de referência 3.14.10. O texto de licença acompanha a biblioteca padrão. | O arquivo público da variante `install_only_stripped` da release `20261110` foi conferido. 4.602 arquivos selados, incluindo o executável e a biblioteca principal, coincidem. Dois marcadores locais e um arquivo de configuração da instalação ainda precisam de uma receita de reconstrução. |
| Venv | 91 distribuições inventariadas por `*.dist-info/METADATA`. 46 declaram `License-Expression`, duas carecem de declaração útil no METADATA, mas trazem textos Apache-2.0 e MIT, respectivamente. Três carecem de arquivo de licença identificado. | As 91 wheels de origem tiveram seus digests conferidos. Ainda faltam avisos aplicáveis, a origem de arquivos derivados da instalação e os itens auxiliares descritos abaixo. |
| llama.cpp | Release `b7966`, licença MIT presente, SHA do arquivo publicado conferido nos metadados da release. O executável no bundle tem SHA próprio no manifesto. | 46 arquivos do componente coincidem com a release, incluindo o executável do servidor e oito arquivos resolvidos de links internos. O 47º arquivo é o peso GGUF, conferido na origem separada. |
| Pesos GGUF | A revisão publicada `09816acd5d99df7be770d85ea30822623dab342c` declara Apache-2.0. O digest de 105.454.432 bytes publicado para o blob coincide com o manifesto conferido no bundle. | Confirmar os avisos aplicáveis na distribuição final. |

[Origem Hermes](https://github.com/NousResearch/hermes-agent/tree/0d1146454c1f98757ec420f14ab480c29dc8367e) · [Release llama.cpp](https://github.com/ggml-org/llama.cpp/releases/tag/b7966) · [Metadados versionados dos pesos](https://huggingface.co/api/models/bartowski/SmolLM2-135M-Instruct-GGUF/revision/09816acd5d99df7be770d85ea30822623dab342c?blobs=true)

O `uv.lock` público do Hermes (1.244.669 bytes, SHA-256 `d62b333e2f7dd30426cfe25f4d03edb3b9bca63253a48c00e68926c188af7494`) identificou uma wheel compatível com as tags instaladas para 89 distribuições. As duas bibliotecas de teste fora do lock foram conferidas nos metadados da versão publicada no PyPI. O SHA-256 de cada wheel correspondeu à sua origem e 4.883 entradas de payload coincidiram com os arquivos instalados. A comparação excluiu os `RECORD` regenerados e não cobre arquivos derivados que existem só na instalação. Doze scripts auxiliares de uma wheel e um arquivo de dados de outra não estavam no destino de instalação convencional nem apareciam com os mesmos bytes no manifesto. A ausência não qualifica o comportamento operacional. [Lockfile pinado](https://github.com/NousResearch/hermes-agent/blob/0d1146454c1f98757ec420f14ab480c29dc8367e/uv.lock) · [PyPI pytest](https://pypi.org/project/pytest/9.0.2/) · [PyPI pytest-asyncio](https://pypi.org/project/pytest-asyncio/1.3.0/)

A variante CPython verificada tem SHA-256 `c2ff2e97422f5d3896a16e0317fd212ba977bbf2688d93a6f7a03d817506bd30`. Dos 4.602 arquivos coincidentes, 1.048 eram links no arquivo público com os mesmos bytes após resolução interna. Os três restantes no bundle são o marcador de build, o marcador de gestão externa e o arquivo de metadados de compilação. Apenas parte das diferenças de metadados se explica pela relocação do prefixo. O teste não executou o interpretador. [Release CPython](https://github.com/astral-sh/python-build-standalone/releases/tag/20261110)

## Varredura e recuperação da revisão

A varredura local de todos os membros regulares procurou cabeçalhos PEM de chaves privadas, padrões de tokens de serviços e nomes sensíveis. Foram encontrados 15 sinais de cabeçalhos, 61 de formato de token e 11 de nomes sensíveis, por categoria e arquivo. Categorias podem se sobrepor. Os 86 arquivos distintos sinalizados correspondem a blobs de fontes públicas fixadas. No Hermes, os sinais coincidem com os objetos da árvore declarada. O único sinal no venv coincide com o fonte do pacote `cryptography` 50.0.2. A comparação usou identificadores de objetos Git, enquanto o inventário dos bytes do bundle foi conferido em SHA-256. A origem pública reduz a incerteza desses sinais, mas não identifica todos os segredos possíveis nem substitui a revisão dos artefatos distribuídos. [Código-fonte do pacote](https://github.com/pyca/cryptography/tree/4dda5c7fe4ae71b8925f2551910a0ef959df9c7a)

Para repetir a revisão estática com acesso autorizado aos arquivos, registre os dois digests com `sha256sum`. Use um leitor tar em fluxo sem extrair sobre o checkout, confronte a cópia interna do manifesto, aceite apenas diretórios esperados e arquivos regulares do inventário, e faça a igualdade entre os conjuntos de entradas e os hashes SHA-256 de cada membro. Para a cópia expandida, confira tipos sem seguir links, tamanho e digest pelo mesmo inventário. Leia somente os cabeçalhos `Name`, `Version`, `License-Expression`, `License` e classificadores de licença do venv. Exporte apenas totais de varredura e metadados de licença. O verificador de implantação documenta as checagens adicionais que o runner deve fazer com o digest aprovado. [Verificador do manifesto](../../integrations/acp_manifest.py)

## Entrega autorizada

O GitHub Actions demonstrou delegação de cgroup v2 no ensaio sintético do PR #163. Nesta sessão Codex Cloud, a montagem cgroup v2 está somente para leitura. Nenhum processo do bundle foi executado.

O empacotamento byte a byte foi reproduzido **a partir da mesma árvore expandida já verificada**, sem gravar outro arquivo. Use GNU tar 1.35 e Zstandard 1.5.7 no diretório que contém `bundle/` e `manifest.json`:

```bash
set -o pipefail
tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -cf - -- bundle manifest.json | zstd -q -c | sha256sum
```

O tar descomprimido voltou a gerar o SHA-256 `31788ec454f05db5d8bec0354aa3dc9afa8a3ceece5efd0d5e9799d0fadbacde`. O resultado compactado foi idêntico ao digest do candidato. Para reconstruir a árvore em outro runner ainda é preciso fechar a proveniência e as receitas de instalação dos artefatos que a compõem.

O repositório e seus mecanismos de publicação são públicos. Nenhum canal privado existente e autorizado foi verificado para entregar o bundle ao runner. A reconstrução no runner com fontes públicas fixadas é alternativa de preparação. Hoje faltam a proveniência fechada dos artefatos de runtime, uma receita reproduzível para montar o conteúdo expandido a partir das origens. Uma reconstrução que gere bytes diferentes precisa de uma nova revisão e aprovação para seus próprios digests. Não houve upload do candidato nem despacho de execução Hermes. [Prova de delegação](https://github.com/gasparcsneto/Reddington/actions/runs/51427191978) · [Procedimento de qualificação](cloud-only-operational-qualification.md)

O ensaio intermediário PostgreSQL do PR #164 e os requisitos H1–H7 para hosts independentes permanecem registrados. A aprovação da topologia e a rota privada entre hosts continuam sendo gates distintos do laboratório multi-container. [CI do #164](https://github.com/gasparcsneto/Reddington/actions/runs/51598050099)

O lote sucessor implementa a construção de candidato a partir das origens fixadas e o fluxo de comparação em dois runners. A autorização e a execução operacional permanecem separadas. [Reconstrução governada](hermes-reconstruction.md)
