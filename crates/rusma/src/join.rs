//! Small future combinators used by generated include loading.

use std::future::Future;

/// Await two futures concurrently.
pub async fn join2<A, B, FA, FB>(a: FA, b: FB) -> (A, B)
where
    FA: Future<Output = A>,
    FB: Future<Output = B>,
{
    tokio::join!(a, b)
}

/// Await three futures concurrently.
pub async fn join3<A, B, C, FA, FB, FC>(a: FA, b: FB, c: FC) -> (A, B, C)
where
    FA: Future<Output = A>,
    FB: Future<Output = B>,
    FC: Future<Output = C>,
{
    tokio::join!(a, b, c)
}

/// Await four futures concurrently.
pub async fn join4<A, B, C, D, FA, FB, FC, FD>(a: FA, b: FB, c: FC, d: FD) -> (A, B, C, D)
where
    FA: Future<Output = A>,
    FB: Future<Output = B>,
    FC: Future<Output = C>,
    FD: Future<Output = D>,
{
    tokio::join!(a, b, c, d)
}
