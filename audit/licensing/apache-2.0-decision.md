# Licença pretendida e resolução técnica · Continuidade 004

O proprietário escolheu Apache License 2.0 e autorizou o produto quando os critérios da Fase 0 e o gate de licenciamento estiverem verificados. A autorização não inclui merge, publicação de release ou contratação de serviço pago. [Decisão no PR #1](https://github.com/gasparcsneto/Reddington/pull/1#issuecomment-7716059224)

| Licença | Redistribuição | Diferença relevante para Reddington |
|---|---|---|
| MIT | Preserva copyright e permissão nas cópias ou porções substanciais. | Permissiva e curta. Ausência de uma concessão de patentes com o detalhamento da Apache 2.0. [Texto MIT](https://opensource.org/license/mit) |
| Apache-2.0 | Inclui texto da licença, atribuições existentes, avisos de modificação e NOTICE aplicável nos cenários da seção 4. | Concessão expressa de patentes com condição de término. A seção 6 trata de marcas. Permite publicar componentes permissivos compatíveis com atribuições próprias. [Texto Apache](https://www.apache.org/licenses/LICENSE-2.0.txt) |
| AGPL-3.0 | Copyleft. A seção 13 exige oferta do código-fonte correspondente a usuários em interação remota quando o programa coberto é modificado. | Exigiria uma política de distribuição e serviços diferente. A compatibilidade na direção de uma combinação sob termos copyleft não autoriza redistribuir componente AGPL sob Apache apenas. [Texto AGPL](https://www.gnu.org/licenses/agpl-3.0.html) |

## Grafo efetivamente resolvido

O candidato foi resolvido em diretório temporário sem código de produto. O manifesto exato usa Axum 0.8.6, Tokio 1.48.0, rusqlite 0.37.0 com SQLite incluído, Serde 1.0.228 e serde_json 1.0.145. Rust 1.92.0 selecionou 59 crates no lockfile, 56 no grafo alvo Linux x86-64. SHA-256 do lockfile esperado `96b5ee8fc45818fb0392ddf0b228350c2a099e5bbc60db9f8d8491a073e1e12d`. O inventário registra checksums do registro, os termos declarados e os termos aplicáveis escolhidos quando havia opção. MIT, BSD-3-Clause, Apache-2.0, BSL-1.0 e Zlib são permissivas no contexto analisado. Unicode-3.0 foi preservada como obrigação cumulativa para unicode-ident. A amalgamação SQLite 3.50.2 incluída pelo crate tem declaração upstream de domínio público. [Inventário](f1-dependencies.csv) · [Textos e atribuições](f1-third-party.txt) · [SQLite](https://sqlite.org/copyright.html)

React e TypeScript são candidatos futuros com famílias permissivas MIT e Apache-2.0, respectivamente. A primeira interface pode usar HTML, CSS e JavaScript próprios sem dependência npm. React Flow e demais candidatos ficam sujeitos à versão, edição, plugins e novo lockfile. Redis, PostgreSQL e JetStream permanecem opcionais; licença do servidor, versão e imagem serão verificadas no incremento que decidir distribuí-los. [React](https://github.com/facebook/react/blob/main/LICENSE) · [TypeScript](https://github.com/microsoft/TypeScript/blob/main/LICENSE.txt)

Nenhum código, teste, template, workflow distribuído por terceiros ou ativo do n8n integra a implementação. O laboratório original é material de pesquisa com fixtures autorais. Nenhum componente Hermes faz parte da fatia inicial. Para eventual integração, prefira contrato externo; qualquer incorporação passa por revisão por arquivo, revisão upstream, dependências e avisos. O MIT raiz do Hermes e as exceções inventariadas têm validade conforme o caminho. Preserve o NOTICE do plugin Apache-2.0 se incorporado e exclua credenciais e configuração OAuth da Nous da redistribuição. [Auditoria anterior](README.md)

## Parecer técnico e riscos residuais

O recorte inicial autoral em Apache-2.0, no alvo Linux avaliado e com o lockfile acima, não apresentou impedimento de compatibilidade identificado. O texto oficial foi copiado byte a byte e seu SHA-256 é `cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30`. As atribuições acompanham o repositório. Decisões sobre redistribuição futura em outros targets, marca, patentes, eventuais cláusulas de provedores e componentes externos exigem revisão do artefato efetivamente distribuído. Este registro é uma auditoria técnica e não substitui parecer jurídico profissional. [Licença](../../LICENSE) · [NOTICE](../../NOTICE)

A camada SSE usou diretamente `futures-util 0.3.34`, já presente no grafo qualificado. O produto alterou a lista de dependências do próprio pacote, preservando os mesmos 59 registros de distribuição e checksums da auditoria. O teste offline compara cada entrada efetivamente versionada ao inventário.
