# Data notice

This directory ships no log data. `tools/fetch-hdfs-demo.py` rebuilds `blocks/` and
`truth.ids` from LogHub's HDFS_v1 dataset, downloaded from its publisher. `MANIFEST.in` checks
the result byte for byte before anything is replayed.

The data comes from **Loghub** (https://github.com/logpai/loghub), Zenodo
doi:10.5281/zenodo.8196385, listed there under CC BY 4.0, with this notice:

> The datasets are freely available for research or academic work, subject to the following
> condition: For any usage or distribution of the loghub datasets, please refer to the loghub
> repository URL (https://github.com/logpai/loghub) and cite the following loghub paper where
> applicable. The above license notice shall be included in all copies of the datasets.

Please cite:
- Jieming Zhu, Shilin He, Pinjia He, Jinyang Liu, Michael R. Lyu. "Loghub: A Large Collection
  of System Log Datasets for AI-driven Log Analytics." IEEE ISSRE, 2023.
  https://arxiv.org/abs/2008.06448
- Wei Xu, Ling Huang, Armando Fox, David Patterson, Michael Jordan. "Detecting Large-Scale
  System Problems by Mining Console Logs." SOSP, 2009. (HDFS_v1)

`tape.jsonl` holds only Jev's answers, keyed by request hashes. `ids.txt` lists the 400 block
ids: 100 anomalous and 300 normal, drawn at random (seed 20261218) from the first 70% of
HDFS_v1's blocks, leaving out the 300 used to tune the question.
